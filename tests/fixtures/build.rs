#![allow(unused_crate_dependencies)]

// Linked only so Cargo builds these artifacts for the standalone fixture
// compile in fixture_externs; the fixture itself links them via --extern.
extern crate acp_adapter as _;
extern crate anyhow as _;
extern crate serde_json as _;
extern crate uuid as _;

#[allow(dead_code)]
#[path = "../support/temp_dir.rs"]
mod temp_dir;

use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=tests/fixtures");
    println!("cargo::rerun-if-changed=tests/support/temp_dir.rs");
    // The fixture self-test target includes the integration module under this
    // cfg; the standalone fixture compile below passes it only for native builds.
    println!("cargo::rustc-check-cfg=cfg(forgra_fixture_integration)");
    println!("cargo::rustc-cfg=forgra_fixture_integration");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Only the library tests include this module. Building Forgra itself does not require Git
    // or a linker for a test executable (for example, during a cross-target cargo check).
    let module = match build_fixtures(&out) {
        Ok(()) => include_str!("lib.rs").to_owned(),
        Err(error) => {
            // An absent input makes Cargo retry a transient fixture failure on the next build.
            println!(
                "cargo::rerun-if-changed={}",
                out.join("retry-test-fixtures").display()
            );
            let message = format!("building test fixtures: {error}");
            format!("compile_error!({message:?});")
        }
    };
    fs::write(out.join("test-fixtures.rs"), module)
}

fn build_fixtures(out: &Path) -> io::Result<()> {
    let output_path = out.join("fake-harness.exe");
    let mut args: Vec<String> = vec![
        "tests/fixtures/fake_harness.rs".to_owned(),
        "--edition=2024".to_owned(),
        "--target".to_owned(),
        env::var("TARGET").unwrap(),
    ];
    let native = env::var("HOST").as_deref() == Ok(env::var("TARGET").unwrap().as_str());
    if native {
        let (externs, search_dirs) = fixture_externs(out)?;
        args.push("--cfg".to_owned());
        args.push("forgra_fixture_integration".to_owned());
        for (name, path) in externs {
            args.push("--extern".to_owned());
            args.push(format!("{}={}", name, path.display()));
        }
        for dir in search_dirs {
            args.push("-L".to_owned());
            args.push(format!("dependency={}", dir.display()));
        }
    }
    if let Some(linker) = env::var_os("RUSTC_LINKER") {
        let mut flag = String::from("linker=");
        flag.push_str(&linker.to_string_lossy());
        args.push("-C".to_owned());
        args.push(flag);
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // The library tests embed this executable. Omit the absolute PDB path
        // and use a reproducible PE timestamp so identical builds can share it.
        args.push("-C".to_owned());
        args.push("strip=debuginfo".to_owned());
        args.push("-C".to_owned());
        args.push("link-arg=/Brepro".to_owned());
    }
    args.push("-o".to_owned());
    args.push(output_path.display().to_string());
    // A response file keeps hundreds of search directories within Windows
    // command-line limits.
    let response = out.join("fake-harness-args.rsp");
    let mut text = String::new();
    for arg in &args {
        let arg = arg.replace('\\', "/");
        if arg.chars().any(|ch| ch.is_whitespace()) {
            text.push('"');
            text.push_str(&arg);
            text.push('"');
        } else {
            text.push_str(&arg);
        }
        text.push('\n');
    }
    fs::write(&response, text)?;
    let status = Command::new(env::var_os("RUSTC").unwrap())
        .arg(format!("@{}", response.display()))
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "compiling fake harness: {status}"
        )));
    }

    build_git_seed(out, "git-seed.rs", &[("README.md", "initial\n")])?;
    build_git_seed(out, "tui-git-seed.rs", &[("tracked.txt", "base\n")])?;
    Ok(())
}

fn build_git_seed(out: &Path, output_file: &str, files: &[(&str, &str)]) -> io::Result<()> {
    let seed = temp_dir::TestTempDir::new()?;
    let root = seed.path();
    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        // A build started from a Git hook can inherit the caller's index or worktree.
        for (key, _) in env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }
        let output = command
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("no-global-config"))
            .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z")
            .args(args)
            .output()
            .map_err(|err| io::Error::other(format!("running git {args:?}: {err}")))?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        Ok(())
    };
    git(&[
        "-c",
        "core.logAllRefUpdates=false",
        "init",
        "--template=",
        "--initial-branch=main",
    ])?;
    File::options()
        .append(true)
        .open(root.join(".git/config"))?
        .write_all(include_bytes!("gitconfig"))?;
    fs::create_dir_all(root.join(".git/info"))?;
    fs::write(root.join(".git/info/exclude"), "")?;
    for (path, content) in files {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, content)?;
    }
    let mut add_args = vec!["add"];
    add_args.extend(files.iter().map(|(path, _)| *path));
    git(&add_args)?;
    git(&["commit", "-m", "initial"])?;
    // Recreate the index without the temporary files' filesystem timestamps.
    git(&["read-tree", "HEAD"])?;

    let mut output = File::create(out.join(output_file))?;
    writeln!(output, "&[")?;
    write_seed_files(root, root, &mut output)?;
    writeln!(output, "]")
}

fn write_seed_files(root: &Path, dir: &Path, output: &mut File) -> io::Result<()> {
    let mut entries = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            write_seed_files(root, &path, output)?;
        } else {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            writeln!(output, "({relative:?}, &{:?}),", fs::read(path)?)?;
        }
    }
    Ok(())
}

// The integration module uses these package dependencies. They are also
// build-dependencies, so their artifacts exist before this script runs.
const FIXTURE_EXTERNS: [&str; 4] = ["acp_adapter", "anyhow", "serde_json", "uuid"];

type FixtureExterns = (Vec<(&'static str, PathBuf)>, Vec<PathBuf>);

fn fixture_externs(out: &Path) -> io::Result<FixtureExterns> {
    // OUT_DIR is either <profile>/build/<package>-<hash>/out or
    // <profile>/build/<package>/<hash>/out depending on Cargo's layout.
    let profile = out
        .ancestors()
        .skip(1)
        .find(|path| path.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| io::Error::other("unexpected OUT_DIR layout"))?;
    let mut dirs = Vec::new();
    let deps = profile.join("deps");
    if deps.is_dir() {
        dirs.push(deps);
    }
    let build_dir = profile.join("build");
    if build_dir.is_dir() {
        collect_out_dirs(&build_dir, 3, &mut dirs)?;
    }
    dirs.sort();
    dirs.dedup();
    let mut externs = Vec::new();
    for name in FIXTURE_EXTERNS {
        let path = find_rlib(&dirs, name).ok_or_else(|| {
            io::Error::other(format!("missing build artifact for fixture extern {name}"))
        })?;
        externs.push((name, path));
    }
    Ok((externs, dirs))
}

fn collect_out_dirs(dir: &Path, depth: usize, dirs: &mut Vec<PathBuf>) -> io::Result<()> {
    if depth == 0 || !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if !path.is_dir() {
            continue;
        }
        if path.file_name().is_some_and(|name| name == "out") {
            dirs.push(path);
        } else {
            collect_out_dirs(&path, depth - 1, dirs)?;
        }
    }
    Ok(())
}

fn find_rlib(dirs: &[PathBuf], crate_name: &str) -> Option<PathBuf> {
    let prefix = format!("lib{crate_name}-");
    let mut candidates = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if file_name.starts_with(&prefix) && file_name.ends_with(".rlib") {
                candidates.push(path);
            }
        }
    }
    candidates.into_iter().max_by_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
    })
}
