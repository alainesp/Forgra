use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=tests/fixtures");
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
    let mut compiler = Command::new(env::var_os("RUSTC").unwrap());
    compiler.args([
        "tests/fixtures/fake_harness.rs",
        "--edition=2021",
        "--target",
    ]);
    compiler.arg(env::var_os("TARGET").unwrap());
    if let Some(linker) = env::var_os("RUSTC_LINKER") {
        let mut flag = std::ffi::OsString::from("linker=");
        flag.push(linker);
        compiler.arg("-C").arg(flag);
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // The library tests embed this executable. Omit the absolute PDB path
        // and use a reproducible PE timestamp so identical builds can share it.
        compiler.args(["-C", "strip=debuginfo", "-C", "link-arg=/Brepro"]);
    }
    let status = compiler
        .arg("-o")
        .arg(out.join("fake-harness.exe"))
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "compiling fake harness: {status}"
        )));
    }

    let seed = tempfile::tempdir()?;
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
    fs::write(root.join("README.md"), "initial\n")?;
    git(&["add", "README.md"])?;
    git(&["commit", "-m", "initial"])?;
    // Recreate the index without the temporary README's filesystem timestamps.
    git(&["read-tree", "HEAD"])?;

    let mut output = File::create(out.join("git-seed.rs"))?;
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
