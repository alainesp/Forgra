use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

use anyhow::{Result, anyhow, bail};
use camino::Utf8Path;
use portable_pty::CommandBuilder;
use tokio::process::Command as TokioCommand;

use crate::bounded_process::{
    ProcessOptions, ProcessTermination, VSDEVCMD_TIMEOUT, VSWHERE_TIMEOUT, run_blocking_command,
};
use crate::harness_config::{
    ProjectEnvironmentConfig, ProjectEnvironmentSetup, ProjectEnvironmentSetupKind,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectCommandEnvironment {
    variables: Vec<(String, OsString)>,
    fingerprint: Option<String>,
}

impl ProjectCommandEnvironment {
    fn new(setup: &ProjectEnvironmentSetup, variables: Vec<(String, OsString)>) -> Self {
        let variables = normalize_environment_variables(variables);
        let fingerprint =
            (!variables.is_empty()).then(|| environment_fingerprint(setup, &variables));
        Self {
            variables,
            fingerprint,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.variables.is_empty()
    }

    pub fn fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }

    pub fn variables(&self) -> &[(String, OsString)] {
        &self.variables
    }

    #[cfg(test)]
    pub(crate) fn for_test_fingerprint(fingerprint: &str) -> Self {
        Self {
            variables: vec![(
                "FORGRA_TEST_ENVIRONMENT".to_owned(),
                OsString::from(fingerprint),
            )],
            fingerprint: Some(fingerprint.to_owned()),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test_vars(vars: &[(&str, &str)]) -> Self {
        let variables = normalize_environment_variables(
            vars.iter()
                .map(|(key, value)| ((*key).to_owned(), OsString::from(value)))
                .collect(),
        );
        Self {
            variables,
            fingerprint: None,
        }
    }

    pub fn apply_to_std_command(&self, command: &mut StdCommand) {
        for (key, value) in &self.variables {
            command.env(key, value);
        }
    }

    pub fn apply_to_tokio_command(&self, command: &mut TokioCommand) {
        for (key, value) in &self.variables {
            command.env(key, value);
        }
    }

    pub fn apply_to_pty_command(&self, command: &mut CommandBuilder) {
        for (key, value) in &self.variables {
            command.env(key, value);
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectEnvironmentResolution {
    pub environment: ProjectCommandEnvironment,
    pub warning: Option<String>,
}

pub fn resolve_project_environment(
    base: &Utf8Path,
    config: &ProjectEnvironmentConfig,
) -> ProjectEnvironmentResolution {
    static CACHE: OnceLock<Mutex<ProjectEnvironmentCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(ProjectEnvironmentCache::default()));
    let provider = RealProjectEnvironmentProvider;
    resolve_project_environment_with_cache(base, config, &provider, cache)
}

#[derive(Debug, Default)]
struct ProjectEnvironmentCache {
    entries: BTreeMap<ProjectEnvironmentCacheKey, ProjectEnvironmentCacheEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ProjectEnvironmentCacheKey {
    project: String,
    setup: ProjectEnvironmentSetup,
}

#[derive(Debug, Clone)]
enum ProjectEnvironmentCacheEntry {
    Ready(ProjectCommandEnvironment),
    InFlight(Arc<ProjectEnvironmentInFlight>),
}

#[derive(Debug, Default)]
struct ProjectEnvironmentInFlight {
    resolution: Mutex<Option<ProjectEnvironmentResolution>>,
    completed: Condvar,
}

impl ProjectEnvironmentInFlight {
    fn wait(&self) -> ProjectEnvironmentResolution {
        let mut guard = self
            .resolution
            .lock()
            .expect("project environment in-flight lock");
        while guard.is_none() {
            guard = self
                .completed
                .wait(guard)
                .expect("project environment in-flight wait");
        }
        let mut resolution = guard
            .as_ref()
            .expect("project environment resolution")
            .clone();
        resolution.warning = None;
        resolution
    }

    fn complete(&self, resolution: ProjectEnvironmentResolution) {
        let mut guard = self
            .resolution
            .lock()
            .expect("project environment in-flight lock");
        *guard = Some(resolution);
        self.completed.notify_all();
    }
}

trait ProjectEnvironmentProvider {
    fn supported(&self, setup: &ProjectEnvironmentSetup) -> bool;
    fn capture_environment(
        &self,
        base: &Utf8Path,
        setup: &ProjectEnvironmentSetup,
    ) -> Result<Vec<(String, OsString)>>;
}

fn resolve_project_environment_with_cache(
    base: &Utf8Path,
    config: &ProjectEnvironmentConfig,
    provider: &dyn ProjectEnvironmentProvider,
    cache: &Mutex<ProjectEnvironmentCache>,
) -> ProjectEnvironmentResolution {
    let Some(setup) = config.setup.as_ref() else {
        return ProjectEnvironmentResolution::default();
    };
    let key = ProjectEnvironmentCacheKey {
        project: project_cache_key(base),
        setup: setup.clone(),
    };
    let in_flight = {
        let mut cache = cache.lock().expect("project environment cache lock");
        match cache.entries.get(&key).cloned() {
            Some(ProjectEnvironmentCacheEntry::Ready(environment)) => {
                return ProjectEnvironmentResolution {
                    environment,
                    warning: None,
                };
            }
            Some(ProjectEnvironmentCacheEntry::InFlight(in_flight)) => {
                drop(cache);
                return in_flight.wait();
            }
            None => {
                let in_flight = Arc::new(ProjectEnvironmentInFlight::default());
                cache.entries.insert(
                    key.clone(),
                    ProjectEnvironmentCacheEntry::InFlight(Arc::clone(&in_flight)),
                );
                in_flight
            }
        }
    };

    let resolution = resolve_project_environment_uncached(base, setup, provider);
    let resolution = complete_project_environment_in_flight(&key, in_flight, resolution, cache);
    if let Some(warning) = &resolution.warning {
        tracing::warn!("{warning}");
    }
    resolution
}

fn complete_project_environment_in_flight(
    key: &ProjectEnvironmentCacheKey,
    in_flight: Arc<ProjectEnvironmentInFlight>,
    resolution: ProjectEnvironmentResolution,
    cache: &Mutex<ProjectEnvironmentCache>,
) -> ProjectEnvironmentResolution {
    {
        let mut cache = cache.lock().expect("project environment cache lock");
        debug_assert!(
            matches!(
                cache.entries.get(key),
                Some(ProjectEnvironmentCacheEntry::InFlight(current))
                    if Arc::ptr_eq(current, &in_flight)
            ),
            "project environment in-flight cache entry changed before completion"
        );
        if project_environment_resolution_is_cacheable(&resolution) {
            cache.entries.insert(
                key.clone(),
                ProjectEnvironmentCacheEntry::Ready(resolution.environment.clone()),
            );
        } else {
            cache.entries.remove(key);
        }
    }
    in_flight.complete(resolution.clone());
    resolution
}

fn project_environment_resolution_is_cacheable(resolution: &ProjectEnvironmentResolution) -> bool {
    resolution.warning.is_none() && !resolution.environment.is_empty()
}

fn resolve_project_environment_uncached(
    base: &Utf8Path,
    setup: &ProjectEnvironmentSetup,
    provider: &dyn ProjectEnvironmentProvider,
) -> ProjectEnvironmentResolution {
    if !provider.supported(setup) {
        return ProjectEnvironmentResolution {
            environment: ProjectCommandEnvironment::default(),
            warning: Some(format!(
                "project environment setup '{}' is not supported on this OS; continuing without injected environment",
                setup.display_label()
            )),
        };
    }
    match provider.capture_environment(base, setup) {
        Ok(captured) => {
            let delta = environment_delta(current_process_environment(), captured);
            ProjectEnvironmentResolution {
                environment: ProjectCommandEnvironment::new(setup, delta),
                warning: None,
            }
        }
        Err(error) => ProjectEnvironmentResolution {
            environment: ProjectCommandEnvironment::default(),
            warning: Some(format!(
                "project environment setup '{}' failed: {error:#}; continuing without injected environment",
                setup.display_label()
            )),
        },
    }
}

struct RealProjectEnvironmentProvider;

impl ProjectEnvironmentProvider for RealProjectEnvironmentProvider {
    fn supported(&self, setup: &ProjectEnvironmentSetup) -> bool {
        match setup.kind {
            ProjectEnvironmentSetupKind::VisualStudioDevShell => cfg!(windows),
        }
    }

    fn capture_environment(
        &self,
        base: &Utf8Path,
        setup: &ProjectEnvironmentSetup,
    ) -> Result<Vec<(String, OsString)>> {
        match setup.kind {
            ProjectEnvironmentSetupKind::VisualStudioDevShell => {
                capture_visual_studio_dev_shell_environment(base, setup)
            }
        }
    }
}

fn capture_visual_studio_dev_shell_environment(
    base: &Utf8Path,
    setup: &ProjectEnvironmentSetup,
) -> Result<Vec<(String, OsString)>> {
    if !setup.installation.eq_ignore_ascii_case("latest") {
        bail!(
            "unsupported Visual Studio installation selector '{}'",
            setup.installation
        );
    }
    let installation_path = latest_visual_studio_installation_path(base)?;
    let vsdevcmd = installation_path
        .join("Common7")
        .join("Tools")
        .join("VsDevCmd.bat");
    if !vsdevcmd.is_file() {
        bail!("VsDevCmd.bat not found at {}", vsdevcmd.display());
    }
    validate_visual_studio_arch("host_arch", &setup.host_arch)?;
    validate_visual_studio_arch("target_arch", &setup.target_arch)?;
    capture_cmd_environment(base, &vsdevcmd, &setup.host_arch, &setup.target_arch)
}

fn validate_visual_studio_arch(field: &str, value: &str) -> Result<()> {
    if matches!(value, "x86" | "x64" | "arm" | "arm64") {
        Ok(())
    } else {
        bail!("unsupported Visual Studio {field} '{value}'")
    }
}

fn latest_visual_studio_installation_path(base: &Utf8Path) -> Result<PathBuf> {
    let vswhere = vswhere_path()?;
    let mut command = StdCommand::new(&vswhere);
    crate::repo_temp::apply_repo_temp_env_std(
        &mut command,
        Some(base),
        crate::repo_temp::RepoTempMode::CreateIfRepo,
    );
    command.args([
        "-latest",
        "-products",
        "*",
        "-requires",
        "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
        "-property",
        "installationPath",
    ]);
    let output = run_blocking_command(
        command,
        format!("running {}", vswhere.display()),
        ProcessOptions {
            deadline: Instant::now() + VSWHERE_TIMEOUT,
            timeout: VSWHERE_TIMEOUT,
            termination: ProcessTermination::ChildOnly,
        },
    )?;
    if !output.status.success() {
        bail!(
            "vswhere exited with status {}: {}",
            output
                .status
                .code()
                .map_or_else(|| "unknown".to_owned(), |code| code.to_string()),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let path = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| anyhow!("vswhere found no Visual Studio installation with C++ tools"))?;
    Ok(PathBuf::from(path))
}

#[cfg(windows)]
fn vswhere_path() -> Result<PathBuf> {
    for root in windows_program_files_roots() {
        if let Some(path) = vswhere_in_program_root(&root) {
            return Ok(path);
        }
    }
    bail!("trusted vswhere.exe not found in Program Files")
}

#[cfg(not(windows))]
fn vswhere_path() -> Result<PathBuf> {
    bail!("trusted vswhere.exe discovery is only supported on Windows")
}

#[cfg(windows)]
fn windows_program_files_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for folder_id in [
        &windows_sys::Win32::UI::Shell::FOLDERID_ProgramFilesX64,
        &windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles,
        &windows_sys::Win32::UI::Shell::FOLDERID_ProgramFilesX86,
    ] {
        if let Some(root) =
            windows_known_folder_path(folder_id).filter(|path| path.is_absolute() && path.is_dir())
        {
            push_unique_path(&mut roots, root);
        }
    }
    for name in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = absolute_existing_dir_from_env(name) {
            push_unique_path(&mut roots, root);
        }
    }
    roots
}

#[cfg(windows)]
fn windows_known_folder_path(folder_id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

    let mut raw = std::ptr::null_mut();
    // SAFETY: SHGetKnownFolderPath initializes `raw` on success. The pointer is
    // read as a NUL-terminated UTF-16 string and then released with CoTaskMemFree.
    let hr = unsafe { SHGetKnownFolderPath(folder_id, 0, std::ptr::null_mut(), &mut raw) };
    if hr < 0 || raw.is_null() {
        return None;
    }
    // SAFETY: A successful SHGetKnownFolderPath call returns a valid
    // NUL-terminated UTF-16 buffer owned by the caller.
    let path = unsafe {
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        OsString::from_wide(std::slice::from_raw_parts(raw, len))
    };
    // SAFETY: `raw` was allocated by SHGetKnownFolderPath.
    unsafe {
        CoTaskMemFree(raw.cast());
    }
    Some(PathBuf::from(path))
}

#[cfg(windows)]
fn vswhere_in_program_root(root: &Path) -> Option<PathBuf> {
    trusted_existing_file(
        root.join("Microsoft Visual Studio")
            .join("Installer")
            .join("vswhere.exe"),
    )
}

#[cfg(windows)]
fn absolute_existing_dir_from_env(name: &str) -> Option<PathBuf> {
    let path = absolute_path_from_env(name)?;
    path.is_dir().then_some(path)
}

fn capture_cmd_environment(
    base: &Utf8Path,
    vsdevcmd: &Path,
    host_arch: &str,
    target_arch: &str,
) -> Result<Vec<(String, OsString)>> {
    let script = format!(
        "call \"{}\" -host_arch={} -arch={} >nul && set",
        vsdevcmd.display(),
        shell_escape_cmd_arg(host_arch),
        shell_escape_cmd_arg(target_arch)
    );
    let cmd = trusted_cmd_exe_path()?;
    let mut command = StdCommand::new(&cmd);
    let injected_temp = crate::repo_temp::resolve_repo_temp_dir_override(
        Some(base),
        crate::repo_temp::RepoTempMode::CreateIfRepo,
    );
    if let Some(dir) = &injected_temp {
        crate::repo_temp::apply_temp_env_std(&mut command, dir);
    }
    configure_cmd_capture_args(&mut command, &script);
    let output = run_blocking_command(
        command,
        format!("capturing environment from {}", vsdevcmd.display()),
        ProcessOptions {
            deadline: Instant::now() + VSDEVCMD_TIMEOUT,
            timeout: VSDEVCMD_TIMEOUT,
            termination: ProcessTermination::ProcessTree,
        },
    )?;
    if !output.status.success() {
        bail!(
            "VsDevCmd.bat exited with status {}: {}",
            output
                .status
                .code()
                .map_or_else(|| "unknown".to_owned(), |code| code.to_string()),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let mut captured = parse_set_output(&String::from_utf8_lossy(&output.stdout));
    // Strip our own repo-temp injection when VsDevCmd.bat left TEMP/TMP
    // unchanged so it does not leak into the captured project environment delta.
    if let Some(injected) = &injected_temp {
        let injected_os = injected.as_os_str();
        captured.retain(|(key, value)| {
            let is_temp = key.eq_ignore_ascii_case("TEMP")
                || key.eq_ignore_ascii_case("TMP")
                || (cfg!(unix) && key == "TMPDIR");
            !(is_temp && value.as_os_str() == injected_os)
        });
    }
    Ok(captured)
}

#[cfg(windows)]
fn configure_cmd_capture_args(command: &mut StdCommand, script: &str) {
    use std::os::windows::process::CommandExt;

    command.args(["/d", "/s", "/c"]).raw_arg(script);
}

#[cfg(not(windows))]
fn configure_cmd_capture_args(command: &mut StdCommand, script: &str) {
    command.args(["/d", "/s", "/c", script]);
}

#[cfg(windows)]
fn trusted_cmd_exe_path() -> Result<PathBuf> {
    if let Some(path) = windows_system_directory().and_then(|dir| {
        let path = dir.join("cmd.exe");
        trusted_existing_file(path)
    }) {
        return Ok(path);
    }
    for name in ["SystemRoot", "WINDIR"] {
        if let Some(path) = absolute_path_from_env(name).and_then(|root| {
            let path = root.join("System32").join("cmd.exe");
            trusted_existing_file(path)
        }) {
            return Ok(path);
        }
    }
    if let Some(path) = absolute_path_from_env("COMSPEC")
        .filter(|path| path.is_file() && path_file_name_eq(path, "cmd.exe"))
    {
        return Ok(path);
    }
    bail!("trusted cmd.exe not found")
}

#[cfg(not(windows))]
fn trusted_cmd_exe_path() -> Result<PathBuf> {
    bail!("trusted cmd.exe discovery is only supported on Windows")
}

#[cfg(windows)]
fn windows_system_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buffer = vec![0_u16; 260];
    // SAFETY: The buffer is valid for writes of the provided length.
    let mut len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if len == 0 {
        return None;
    }
    if len as usize >= buffer.len() {
        buffer.resize(len as usize + 1, 0);
        // SAFETY: The resized buffer is valid for writes of the provided length.
        len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
        if len == 0 || len as usize >= buffer.len() {
            return None;
        }
    }
    buffer.truncate(len as usize);
    Some(PathBuf::from(OsString::from_wide(&buffer)))
}

#[cfg(windows)]
fn absolute_path_from_env(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(name)?);
    path.is_absolute().then_some(path)
}

#[cfg(windows)]
fn trusted_existing_file(path: PathBuf) -> Option<PathBuf> {
    (path.is_absolute() && path.is_file()).then_some(path)
}

#[cfg(windows)]
fn path_file_name_eq(path: &Path, expected: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(expected))
}

#[cfg(windows)]
fn push_unique_path(paths: &mut Vec<PathBuf>, path: PathBuf) {
    let key = windows_path_key(&path);
    if !paths
        .iter()
        .any(|existing| windows_path_key(existing) == key)
    {
        paths.push(path);
    }
}

#[cfg(windows)]
fn windows_path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn parse_set_output(text: &str) -> Vec<(String, OsString)> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            (!key.is_empty()).then(|| (key.to_owned(), OsString::from(value)))
        })
        .collect()
}

fn shell_escape_cmd_arg(value: &str) -> String {
    value.replace('"', "")
}

fn current_process_environment() -> Vec<(String, OsString)> {
    std::env::vars_os()
        .filter_map(|(key, value)| key.into_string().ok().map(|key| (key, value)))
        .collect()
}

fn environment_delta(
    baseline: Vec<(String, OsString)>,
    captured: Vec<(String, OsString)>,
) -> Vec<(String, OsString)> {
    let baseline = environment_lookup(baseline);
    normalize_environment_variables(captured)
        .into_iter()
        .filter(|(key, value)| {
            baseline
                .get(&environment_key(key))
                .is_none_or(|baseline| baseline != value)
        })
        .collect()
}

fn environment_lookup(values: Vec<(String, OsString)>) -> BTreeMap<String, OsString> {
    values
        .into_iter()
        .map(|(key, value)| (environment_key(&key), value))
        .collect()
}

fn normalize_environment_variables(values: Vec<(String, OsString)>) -> Vec<(String, OsString)> {
    let mut normalized = BTreeMap::<String, (String, OsString)>::new();
    for (key, value) in values {
        if key.trim().is_empty() {
            continue;
        }
        normalized.insert(environment_key(&key), (key, value));
    }
    normalized.into_values().collect()
}

fn environment_key(key: &str) -> String {
    if cfg!(windows) {
        key.to_ascii_uppercase()
    } else {
        key.to_owned()
    }
}

fn environment_fingerprint(
    setup: &ProjectEnvironmentSetup,
    variables: &[(String, OsString)],
) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    setup.hash(&mut hasher);
    for (key, value) in variables {
        key.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

fn project_cache_key(base: &Utf8Path) -> String {
    let path = fs::canonicalize(base).unwrap_or_else(|_| base.as_std_path().to_path_buf());
    let key = path.to_string_lossy().to_string();
    if cfg!(windows) {
        key.replace('\\', "/").to_ascii_lowercase()
    } else {
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;
    use std::collections::VecDeque;
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    type FakeProviderResult = Result<Vec<(String, OsString)>>;

    #[derive(Debug, Default)]
    struct FakeProvider {
        supported: bool,
        supported_calls: Mutex<u32>,
        calls: Mutex<u32>,
        results: Mutex<VecDeque<FakeProviderResult>>,
    }

    impl FakeProvider {
        fn from_results(results: Vec<FakeProviderResult>) -> Self {
            Self {
                supported: true,
                supported_calls: Mutex::new(0),
                calls: Mutex::new(0),
                results: Mutex::new(results.into()),
            }
        }

        fn success(values: Vec<(String, OsString)>) -> Self {
            Self::from_results(vec![Ok(values)])
        }

        fn failures(messages: &[&str]) -> Self {
            Self::from_results(
                messages
                    .iter()
                    .map(|message| Err(anyhow!((*message).to_owned())))
                    .collect(),
            )
        }

        fn unsupported() -> Self {
            Self {
                supported: false,
                supported_calls: Mutex::new(0),
                calls: Mutex::new(0),
                results: Mutex::new(VecDeque::new()),
            }
        }

        fn calls(&self) -> u32 {
            *self.calls.lock().unwrap()
        }

        fn supported_calls(&self) -> u32 {
            *self.supported_calls.lock().unwrap()
        }
    }

    impl ProjectEnvironmentProvider for FakeProvider {
        fn supported(&self, _setup: &ProjectEnvironmentSetup) -> bool {
            *self.supported_calls.lock().unwrap() += 1;
            self.supported
        }

        fn capture_environment(
            &self,
            _base: &Utf8Path,
            _setup: &ProjectEnvironmentSetup,
        ) -> Result<Vec<(String, OsString)>> {
            *self.calls.lock().unwrap() += 1;
            self.results
                .lock()
                .unwrap()
                .pop_front()
                .expect("fake provider result")
        }
    }

    struct BlockingProvider {
        calls: Mutex<u32>,
        started: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl BlockingProvider {
        fn calls(&self) -> u32 {
            *self.calls.lock().unwrap()
        }
    }

    impl ProjectEnvironmentProvider for BlockingProvider {
        fn supported(&self, _setup: &ProjectEnvironmentSetup) -> bool {
            true
        }

        fn capture_environment(
            &self,
            _base: &Utf8Path,
            _setup: &ProjectEnvironmentSetup,
        ) -> Result<Vec<(String, OsString)>> {
            *self.calls.lock().unwrap() += 1;
            if let Some(started) = self.started.lock().unwrap().take() {
                started.send(()).unwrap();
            }
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            Ok(vec![(
                "FORGRA_BLOCKING_ENV".to_owned(),
                OsString::from("enabled"),
            )])
        }
    }

    struct BlockingFailThenSuccessProvider {
        calls: Mutex<u32>,
        started: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl BlockingFailThenSuccessProvider {
        fn calls(&self) -> u32 {
            *self.calls.lock().unwrap()
        }
    }

    impl ProjectEnvironmentProvider for BlockingFailThenSuccessProvider {
        fn supported(&self, _setup: &ProjectEnvironmentSetup) -> bool {
            true
        }

        fn capture_environment(
            &self,
            _base: &Utf8Path,
            _setup: &ProjectEnvironmentSetup,
        ) -> Result<Vec<(String, OsString)>> {
            let call = {
                let mut calls = self.calls.lock().unwrap();
                *calls += 1;
                *calls
            };
            if call == 1 {
                if let Some(started) = self.started.lock().unwrap().take() {
                    started.send(()).unwrap();
                }
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
                return Err(anyhow!("blocked missing vs"));
            }
            Ok(vec![(
                "FORGRA_RETRY_ENV".to_owned(),
                OsString::from("enabled"),
            )])
        }
    }

    fn vs_config() -> ProjectEnvironmentConfig {
        ProjectEnvironmentConfig {
            setup: Some(ProjectEnvironmentSetup::visual_studio_dev_shell_latest_x64()),
        }
    }

    fn cache_key_for(
        root: &Utf8Path,
        config: &ProjectEnvironmentConfig,
    ) -> ProjectEnvironmentCacheKey {
        ProjectEnvironmentCacheKey {
            project: project_cache_key(root),
            setup: config.setup.as_ref().unwrap().clone(),
        }
    }

    fn wait_for_in_flight_strong_count(
        cache: &Mutex<ProjectEnvironmentCache>,
        key: &ProjectEnvironmentCacheKey,
        expected: usize,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let strong_count = {
                let cache = cache.lock().unwrap();
                match cache.entries.get(key) {
                    Some(ProjectEnvironmentCacheEntry::InFlight(in_flight)) => {
                        Arc::strong_count(in_flight)
                    }
                    _ => 0,
                }
            };
            if strong_count >= expected {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {expected} in-flight references, saw {strong_count}"
            );
            thread::yield_now();
        }
    }

    #[cfg(windows)]
    struct WindowsProcessStateGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        original_cwd: PathBuf,
        originals: Vec<(&'static str, Option<OsString>)>,
    }

    #[cfg(windows)]
    impl WindowsProcessStateGuard {
        fn new(cwd: &Path, path_prepend: &Path, env_updates: &[(&'static str, OsString)]) -> Self {
            use crate::test_support::ENV_LOCK;
            use std::env;

            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let original_cwd = env::current_dir().expect("current directory");
            let original_path = env::var_os("PATH");
            let mut paths = vec![path_prepend.to_path_buf()];
            if let Some(original_path) = &original_path {
                paths.extend(env::split_paths(original_path));
            }
            let joined_path = env::join_paths(paths).expect("join PATH entries");
            let mut originals = vec![("PATH", original_path), ("PATHEXT", env::var_os("PATHEXT"))];
            for (name, _value) in env_updates {
                if !originals.iter().any(|(existing, _)| existing == name) {
                    originals.push((*name, env::var_os(*name)));
                }
            }

            // SAFETY: ENV_LOCK serializes process environment mutation for tests,
            // and this guard restores the original values before releasing it.
            unsafe {
                env::set_var("PATH", joined_path);
                env::set_var("PATHEXT", ".COM;.EXE;.BAT;.CMD");
                for (name, value) in env_updates {
                    env::set_var(*name, value);
                }
            }
            env::set_current_dir(cwd).expect("set test current directory");

            Self {
                _lock: lock,
                original_cwd,
                originals,
            }
        }
    }

    #[cfg(windows)]
    impl Drop for WindowsProcessStateGuard {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.original_cwd);
            for (name, value) in &self.originals {
                restore_env(name, value.as_ref());
            }
        }
    }

    #[cfg(windows)]
    fn restore_env(name: &str, value: Option<&OsString>) {
        // SAFETY: WindowsProcessStateGuard holds ENV_LOCK for this mutation.
        unsafe {
            if let Some(value) = value {
                std::env::set_var(name, value);
            } else {
                std::env::remove_var(name);
            }
        }
    }

    #[cfg(windows)]
    fn required_env_path(name: &str) -> PathBuf {
        std::env::var_os(name)
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("{name} is required"))
    }

    #[cfg(windows)]
    fn run_windows_child_test(test_name: &str, envs: &[(&str, &Path)]) {
        let current_exe = std::env::current_exe().expect("current test executable");
        let mut command = StdCommand::new(current_exe);
        command.arg(test_name).arg("--exact").arg("--nocapture");
        for (name, value) in envs {
            command.env(name, value);
        }
        let output = command
            .output()
            .expect("run child project-environment test");
        assert!(
            output.status.success(),
            "child test {test_name} failed with status {:?}\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn resolver_injects_delta_and_reuses_success_cache() {
        let (_temp, root) = temp_utf8_dir();
        let provider = FakeProvider::success(vec![(
            "FORGRA_TEST_ENV".to_owned(),
            OsString::from("enabled"),
        )]);
        let cache = Mutex::new(ProjectEnvironmentCache::default());

        let first = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);
        let second = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);

        assert_eq!(provider.calls(), 1);
        assert_eq!(provider.supported_calls(), 1);
        assert!(first.warning.is_none());
        assert!(second.warning.is_none());
        assert_eq!(
            first.environment.variables(),
            &[("FORGRA_TEST_ENV".to_owned(), OsString::from("enabled"))]
        );
        assert_eq!(first.environment, second.environment);
        assert!(first.environment.fingerprint().is_some());
    }

    #[test]
    fn resolver_retries_failure_instead_of_caching_empty_result() {
        let (_temp, root) = temp_utf8_dir();
        let provider = FakeProvider::failures(&["missing vs", "still missing vs"]);
        let cache = Mutex::new(ProjectEnvironmentCache::default());

        let first = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);
        let second = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);

        assert_eq!(provider.calls(), 2);
        assert_eq!(provider.supported_calls(), 2);
        assert!(first.environment.is_empty());
        assert!(first.warning.as_deref().unwrap().contains("missing vs"));
        assert!(second.environment.is_empty());
        assert!(
            second
                .warning
                .as_deref()
                .unwrap()
                .contains("still missing vs")
        );
    }

    #[test]
    fn resolver_retries_unsupported_os_instead_of_caching_empty_result() {
        let (_temp, root) = temp_utf8_dir();
        let provider = FakeProvider::unsupported();
        let cache = Mutex::new(ProjectEnvironmentCache::default());

        let first = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);
        let second = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);

        assert_eq!(provider.calls(), 0);
        assert_eq!(provider.supported_calls(), 2);
        assert!(first.environment.is_empty());
        assert!(first.warning.as_deref().unwrap().contains("not supported"));
        assert!(second.environment.is_empty());
        assert!(second.warning.as_deref().unwrap().contains("not supported"));
    }

    #[test]
    fn resolver_retries_empty_success_until_non_empty_environment_is_cached() {
        let (_temp, root) = temp_utf8_dir();
        let provider = FakeProvider::from_results(vec![
            Ok(Vec::new()),
            Ok(vec![(
                "FORGRA_TEST_ENV".to_owned(),
                OsString::from("enabled"),
            )]),
        ]);
        let cache = Mutex::new(ProjectEnvironmentCache::default());

        let empty = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);
        let success =
            resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);
        let cached = resolve_project_environment_with_cache(&root, &vs_config(), &provider, &cache);

        assert_eq!(provider.calls(), 2);
        assert_eq!(provider.supported_calls(), 2);
        assert!(empty.environment.is_empty());
        assert!(empty.warning.is_none());
        assert_eq!(
            success.environment.variables(),
            &[("FORGRA_TEST_ENV".to_owned(), OsString::from("enabled"))]
        );
        assert!(success.warning.is_none());
        assert_eq!(success.environment, cached.environment);
        assert!(cached.warning.is_none());
    }

    #[test]
    fn same_key_concurrency_retries_after_failure_then_caches_success() {
        let (_temp, root) = temp_utf8_dir();
        let config = vs_config();
        let key = cache_key_for(&root, &config);
        let cache = Arc::new(Mutex::new(ProjectEnvironmentCache::default()));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let provider = Arc::new(BlockingFailThenSuccessProvider {
            calls: Mutex::new(0),
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(release_rx),
        });

        let owner_cache = Arc::clone(&cache);
        let owner_provider = Arc::clone(&provider);
        let owner_root = root.clone();
        let owner_config = config.clone();
        let owner = thread::spawn(move || {
            resolve_project_environment_with_cache(
                &owner_root,
                &owner_config,
                owner_provider.as_ref(),
                owner_cache.as_ref(),
            )
        });

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let waiter_count = 3;
        let waiters: Vec<_> = (0..waiter_count)
            .map(|_| {
                let waiter_cache = Arc::clone(&cache);
                let waiter_provider = Arc::clone(&provider);
                let waiter_root = root.clone();
                let waiter_config = config.clone();
                thread::spawn(move || {
                    resolve_project_environment_with_cache(
                        &waiter_root,
                        &waiter_config,
                        waiter_provider.as_ref(),
                        waiter_cache.as_ref(),
                    )
                })
            })
            .collect();

        wait_for_in_flight_strong_count(cache.as_ref(), &key, 2 + waiter_count);
        assert_eq!(provider.calls(), 1);
        release_tx.send(()).unwrap();

        let mut first_wave = vec![owner.join().unwrap()];
        first_wave.extend(waiters.into_iter().map(|waiter| waiter.join().unwrap()));
        assert_eq!(provider.calls(), 1);
        assert_eq!(
            first_wave
                .iter()
                .filter(|resolution| resolution.warning.is_some())
                .count(),
            1
        );
        assert!(
            first_wave
                .iter()
                .all(|resolution| resolution.environment.is_empty())
        );

        let retry = resolve_project_environment_with_cache(
            &root,
            &config,
            provider.as_ref(),
            cache.as_ref(),
        );
        let cached = resolve_project_environment_with_cache(
            &root,
            &config,
            provider.as_ref(),
            cache.as_ref(),
        );

        assert_eq!(provider.calls(), 2);
        assert!(retry.warning.is_none());
        assert_eq!(
            retry.environment.variables(),
            &[("FORGRA_RETRY_ENV".to_owned(), OsString::from("enabled"))]
        );
        assert_eq!(retry.environment, cached.environment);
        assert!(cached.warning.is_none());
    }

    #[test]
    fn uncached_discovery_does_not_hold_cache_lock() {
        let (_temp, root) = temp_utf8_dir();
        let cache = Arc::new(Mutex::new(ProjectEnvironmentCache::default()));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let provider = Arc::new(BlockingProvider {
            calls: Mutex::new(0),
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(release_rx),
        });

        let worker_cache = Arc::clone(&cache);
        let worker_provider = Arc::clone(&provider);
        let worker_root = root.clone();
        let worker = thread::spawn(move || {
            resolve_project_environment_with_cache(
                &worker_root,
                &vs_config(),
                worker_provider.as_ref(),
                worker_cache.as_ref(),
            )
        });

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        {
            let _guard = cache
                .try_lock()
                .expect("cache lock should not be held during uncached discovery");
        }
        let (_other_temp, other_root) = temp_utf8_dir();
        let other_provider = FakeProvider::success(vec![(
            "FORGRA_UNRELATED_ENV".to_owned(),
            OsString::from("enabled"),
        )]);
        let unrelated = resolve_project_environment_with_cache(
            &other_root,
            &vs_config(),
            &other_provider,
            cache.as_ref(),
        );
        assert_eq!(other_provider.calls(), 1);
        assert_eq!(
            unrelated.environment.variables(),
            &[("FORGRA_UNRELATED_ENV".to_owned(), OsString::from("enabled"))]
        );
        release_tx.send(()).unwrap();
        let resolution = worker.join().unwrap();
        assert!(resolution.warning.is_none());
        assert_eq!(
            resolution.environment.variables(),
            &[("FORGRA_BLOCKING_ENV".to_owned(), OsString::from("enabled"))]
        );
    }

    #[test]
    fn concurrent_visual_studio_resolution_captures_same_key_once() {
        let (_temp, root) = temp_utf8_dir();
        let config = vs_config();
        let key = cache_key_for(&root, &config);
        let cache = Arc::new(Mutex::new(ProjectEnvironmentCache::default()));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let provider = Arc::new(BlockingProvider {
            calls: Mutex::new(0),
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(release_rx),
        });

        let owner_cache = Arc::clone(&cache);
        let owner_provider = Arc::clone(&provider);
        let owner_root = root.clone();
        let owner_config = config.clone();
        let owner = thread::spawn(move || {
            resolve_project_environment_with_cache(
                &owner_root,
                &owner_config,
                owner_provider.as_ref(),
                owner_cache.as_ref(),
            )
        });

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let waiter_count = 4;
        let waiters: Vec<_> = (0..waiter_count)
            .map(|_| {
                let waiter_cache = Arc::clone(&cache);
                let waiter_provider = Arc::clone(&provider);
                let waiter_root = root.clone();
                let waiter_config = config.clone();
                thread::spawn(move || {
                    resolve_project_environment_with_cache(
                        &waiter_root,
                        &waiter_config,
                        waiter_provider.as_ref(),
                        waiter_cache.as_ref(),
                    )
                })
            })
            .collect();

        wait_for_in_flight_strong_count(cache.as_ref(), &key, 2 + waiter_count);
        assert_eq!(provider.calls(), 1);
        release_tx.send(()).unwrap();

        let mut resolutions = vec![owner.join().unwrap()];
        resolutions.extend(waiters.into_iter().map(|waiter| waiter.join().unwrap()));
        assert_eq!(provider.calls(), 1);
        assert!(resolutions.iter().all(|resolution| {
            resolution.warning.is_none()
                && resolution.environment.variables()
                    == [("FORGRA_BLOCKING_ENV".to_owned(), OsString::from("enabled"))]
        }));

        let cached = resolve_project_environment_with_cache(
            &root,
            &config,
            provider.as_ref(),
            cache.as_ref(),
        );
        assert_eq!(provider.calls(), 1);
        assert!(cached.warning.is_none());
        assert_eq!(
            cached.environment.variables(),
            &[("FORGRA_BLOCKING_ENV".to_owned(), OsString::from("enabled"))]
        );
    }

    #[cfg(windows)]
    #[test]
    fn capture_cmd_environment_ignores_cwd_and_path_cmd_exe() {
        use std::fs;

        let (_temp, root) = temp_utf8_dir();
        let fake_path_dir = root.join("fake-path").into_std_path_buf();
        let fake_cwd = root.join("fake-cwd").into_std_path_buf();
        fs::create_dir_all(&fake_path_dir).unwrap();
        fs::create_dir_all(&fake_cwd).unwrap();
        let _fake_cmd = crate::test_support::link_fake_harness(&fake_path_dir, "cmd").unwrap();
        let _fake_cwd_cmd = crate::test_support::link_fake_harness(&fake_cwd, "cmd").unwrap();
        let marker = root.join("fake-cmd-marker.txt").into_std_path_buf();
        let vsdevcmd = root.join("VsDevCmd.bat").into_std_path_buf();
        fs::write(
            &vsdevcmd,
            "@echo off\r\nset FORGRA_TEST_VSDEVCMD_CAPTURE=trusted\r\n",
        )
        .unwrap();

        run_windows_child_test(
            "project_environment::tests::capture_cmd_environment_ignores_cwd_and_path_cmd_exe_child",
            &[
                ("FORGRA_TEST_FAKE_CWD", &fake_cwd),
                ("FORGRA_TEST_FAKE_PATH_DIR", &fake_path_dir),
                ("FORGRA_TEST_FAKE_CMD_MARKER", &marker),
                ("FORGRA_TEST_VSDEVCMD", &vsdevcmd),
            ],
        );
    }

    #[cfg(windows)]
    #[test]
    fn capture_cmd_environment_ignores_cwd_and_path_cmd_exe_child() {
        // Subprocess entry dispatched by the parent test through env vars.
        // A plain suite run has no dispatch env and returns immediately.
        if [
            "FORGRA_TEST_FAKE_CWD",
            "FORGRA_TEST_FAKE_PATH_DIR",
            "FORGRA_TEST_FAKE_CMD_MARKER",
            "FORGRA_TEST_VSDEVCMD",
        ]
        .iter()
        .any(|name| std::env::var_os(name).is_none())
        {
            return;
        }
        let fake_cwd = required_env_path("FORGRA_TEST_FAKE_CWD");
        let fake_path_dir = required_env_path("FORGRA_TEST_FAKE_PATH_DIR");
        let marker = required_env_path("FORGRA_TEST_FAKE_CMD_MARKER");
        let vsdevcmd = required_env_path("FORGRA_TEST_VSDEVCMD");

        let _guard = WindowsProcessStateGuard::new(
            &fake_cwd,
            &fake_path_dir,
            &[("FORGRA_FAKE_CMD_MARKER", marker.as_os_str().to_os_string())],
        );
        let fake_cwd_utf8 = Utf8Path::from_path(&fake_cwd).expect("UTF-8 fake cwd");
        let captured = capture_cmd_environment(fake_cwd_utf8, &vsdevcmd, "x64", "x64")
            .expect("capture fake VsDevCmd environment");

        assert!(
            !marker.exists(),
            "PATH/CWD fake cmd.exe should not have been launched"
        );
        assert!(
            captured.iter().any(|(key, value)| key
                .eq_ignore_ascii_case("FORGRA_TEST_VSDEVCMD_CAPTURE")
                && value.to_string_lossy() == "trusted"),
            "expected fake VsDevCmd.bat environment variable in captured environment"
        );
    }

    #[cfg(windows)]
    #[test]
    fn vswhere_path_ignores_cwd_and_path_vswhere_exe() {
        use std::fs;

        let (_temp, root) = temp_utf8_dir();
        let fake_path_dir = root.join("fake-path").into_std_path_buf();
        let fake_cwd = root.join("fake-cwd").into_std_path_buf();
        let program_w6432 = root.join("program-w6432").into_std_path_buf();
        let program_files = root.join("program-files").into_std_path_buf();
        let program_files_x86 = root.join("program-files-x86").into_std_path_buf();
        for dir in [
            &fake_path_dir,
            &fake_cwd,
            &program_w6432,
            &program_files,
            &program_files_x86,
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        let fake_vswhere =
            crate::test_support::link_fake_harness(&fake_path_dir, "vswhere").unwrap();
        let fake_cwd_vswhere =
            crate::test_support::link_fake_harness(&fake_cwd, "vswhere").unwrap();

        run_windows_child_test(
            "project_environment::tests::vswhere_path_ignores_cwd_and_path_vswhere_exe_child",
            &[
                ("FORGRA_TEST_FAKE_CWD", &fake_cwd),
                ("FORGRA_TEST_FAKE_PATH_DIR", &fake_path_dir),
                ("FORGRA_TEST_FAKE_VSWHERE", &fake_vswhere),
                ("FORGRA_TEST_FAKE_CWD_VSWHERE", &fake_cwd_vswhere),
                ("FORGRA_TEST_PROGRAM_W6432", &program_w6432),
                ("FORGRA_TEST_PROGRAM_FILES", &program_files),
                ("FORGRA_TEST_PROGRAM_FILES_X86", &program_files_x86),
            ],
        );
    }

    #[cfg(windows)]
    #[test]
    fn vswhere_path_ignores_cwd_and_path_vswhere_exe_child() {
        // Subprocess entry dispatched by the parent test through env vars.
        if [
            "FORGRA_TEST_FAKE_CWD",
            "FORGRA_TEST_FAKE_PATH_DIR",
            "FORGRA_TEST_FAKE_VSWHERE",
            "FORGRA_TEST_FAKE_CWD_VSWHERE",
            "FORGRA_TEST_PROGRAM_W6432",
            "FORGRA_TEST_PROGRAM_FILES",
            "FORGRA_TEST_PROGRAM_FILES_X86",
        ]
        .iter()
        .any(|name| std::env::var_os(name).is_none())
        {
            return;
        }
        let fake_cwd = required_env_path("FORGRA_TEST_FAKE_CWD");
        let fake_path_dir = required_env_path("FORGRA_TEST_FAKE_PATH_DIR");
        let fake_vswhere = required_env_path("FORGRA_TEST_FAKE_VSWHERE");
        let fake_cwd_vswhere = required_env_path("FORGRA_TEST_FAKE_CWD_VSWHERE");
        let program_w6432 = required_env_path("FORGRA_TEST_PROGRAM_W6432");
        let program_files = required_env_path("FORGRA_TEST_PROGRAM_FILES");
        let program_files_x86 = required_env_path("FORGRA_TEST_PROGRAM_FILES_X86");

        let _guard = WindowsProcessStateGuard::new(
            &fake_cwd,
            &fake_path_dir,
            &[
                ("ProgramW6432", program_w6432.as_os_str().to_os_string()),
                ("ProgramFiles", program_files.as_os_str().to_os_string()),
                (
                    "ProgramFiles(x86)",
                    program_files_x86.as_os_str().to_os_string(),
                ),
            ],
        );
        let result = vswhere_path();

        match result {
            Ok(path) => {
                assert_ne!(
                    windows_path_key(&path),
                    windows_path_key(&fake_vswhere),
                    "PATH fake vswhere.exe should not be selected"
                );
                assert_ne!(
                    windows_path_key(&path),
                    windows_path_key(&fake_cwd_vswhere),
                    "CWD fake vswhere.exe should not be selected"
                );
            }
            Err(error) => {
                let message = format!("{error:#}");
                assert!(
                    message.contains("trusted vswhere.exe not found"),
                    "unexpected vswhere discovery error: {message}"
                );
            }
        }
    }
}
