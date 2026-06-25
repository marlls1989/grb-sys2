// false positives due this being a lil hacky
/// This file exists here so that we can write tests for the build script
/// without having to publish a separate crate.
use anyhow::{Context, anyhow};
use regex::Regex;
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Regex matching a Gurobi library file name, capturing the linker name (the
/// value passed to `-l`, i.e. without the `lib` prefix or file extension).
///
/// Platform specific: macOS ships `libgurobiNNN.dylib`, Linux `libgurobiNNN.so`
/// and Windows `gurobiNNN.lib`. The previous implementation only matched `.so`,
/// which silently failed on macOS.
fn libname_regex() -> Regex {
    if cfg!(windows) {
        // e.g. `gurobi120.lib` -> `gurobi120`
        Regex::new(r"^(gurobi\d+)\.lib$").unwrap()
    } else {
        // e.g. `libgurobi120.so` / `libgurobi130.dylib` -> `gurobiNNN`
        Regex::new(r"^lib(gurobi\d+)\.(?:so|dylib)$").unwrap()
    }
}

fn match_path_for_libname(re: &Regex, filename: &OsStr) -> Option<String> {
    let filename = filename.to_str()?;
    re.captures(filename)
        .map(|caps| caps.get(1).unwrap().as_str().to_owned())
}

fn try_guess_libname(gurobi_libpath: &Path) -> anyhow::Result<String> {
    let re = libname_regex();
    for f in std::fs::read_dir(gurobi_libpath)? {
        let f = f?.file_name();
        if let Some(libname) = match_path_for_libname(&re, &f) {
            return Ok(libname);
        }
    }
    anyhow::bail!(
        "Unable to infer libname: no Gurobi library file found in {}.",
        gurobi_libpath.display()
    )
}

fn get_libname(gurobi_libpath: Option<&Path>) -> anyhow::Result<String> {
    if let Ok(libname) = env::var("GUROBI_LIBNAME") {
        return Ok(libname);
    }
    if let Some(path) = gurobi_libpath {
        return try_guess_libname(path);
    }
    anyhow::bail!("Unable to infer Gurobi libname, set the environment variable GUROBI_LIBNAME=...")
}

/// Locate the Gurobi installation root.
///
/// Prefers `GUROBI_HOME`; if that is unset or empty, falls back to locating the
/// `gurobi_cl` command-line tool on `PATH` and deriving the root from it
/// (`<root>/bin/gurobi_cl` -> `<root>`).
fn guess_gurobi_home() -> anyhow::Result<PathBuf> {
    if let Ok(home) = env::var("GUROBI_HOME") {
        if !home.is_empty() {
            return Ok(PathBuf::from(home));
        }
    }
    find_gurobi_home_via_path()
        .context("GUROBI_HOME is unset/empty and `gurobi_cl` was not found on PATH")
}

/// Search each `PATH` entry for the `gurobi_cl` executable, resolve symlinks,
/// and return the installation root (the parent of the `bin` directory).
fn find_gurobi_home_via_path() -> anyhow::Result<PathBuf> {
    let exe = if cfg!(windows) {
        "gurobi_cl.exe"
    } else {
        "gurobi_cl"
    };
    let path = env::var_os("PATH").ok_or_else(|| anyhow!("PATH is not set"))?;
    for dir in env::split_paths(&path) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            // Resolve symlinks, e.g. /usr/local/bin/gurobi_cl -> <root>/bin/gurobi_cl.
            let real = candidate
                .canonicalize()
                .with_context(|| format!("failed to canonicalize {}", candidate.display()))?;
            // <root>/bin/gurobi_cl -> <root>
            return real
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .ok_or_else(|| anyhow!("{} has no grandparent directory", real.display()));
        }
    }
    anyhow::bail!("`{exe}` not found in any PATH entry")
}

fn try_guess_libpath() -> anyhow::Result<PathBuf> {
    let mut path = guess_gurobi_home()?;
    path.push("lib");
    path.canonicalize()
        .with_context(|| format!("Gurobi library directory {} doesn't exist", path.display()))
}

pub fn main() {
    if cfg!(feature = "build_script_tests") {
        return;
    }
    if std::env::var("DOCS_RS").is_ok() {
        return;
    }
    println!("cargo:rerun-if-env-changed=GUROBI_HOME");
    println!("cargo:rerun-if-env-changed=GUROBI_LIBNAME");
    println!("cargo:rerun-if-env-changed=PATH");

    let libpath = try_guess_libpath();
    match libpath.as_ref() {
        Ok(path) => {
            println!("cargo:rustc-link-search=native={}", path.display())
        }
        Err(e) => println!("cargo:warning={e:#}"),
    }
    match get_libname(libpath.as_deref().ok()) {
        Ok(libname) => println!("cargo:rustc-link-lib=dylib={libname}"),
        Err(err) => {
            println!("cargo:warning=Error: {err:#}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unix_libname_regex() {
        let re = Regex::new(r"^lib(gurobi\d+)\.(?:so|dylib)$").unwrap();
        for (name, expected) in [
            ("libgurobi990.so", Some("gurobi990")),
            ("libgurobi130.dylib", Some("gurobi130")),
            ("libgurobi0.so", Some("gurobi0")),
            ("libgurobi990_light.so", None),
            ("libgurobi130_light.dylib", None),
            ("libGurobiJni95.so", None),
            ("libGurobiJni130.dylib", None),
        ] {
            assert_eq!(
                match_path_for_libname(&re, name.as_ref()).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn test_windows_libname_regex() {
        let re = Regex::new(r"^(gurobi\d+)\.lib$").unwrap();
        for (name, expected) in [
            ("gurobi110.lib", Some("gurobi110")),
            ("gurobi950.lib", Some("gurobi950")),
            ("gurobi1.lib", Some("gurobi1")),
            ("gurobi1300655506.lib", Some("gurobi1300655506")),
            ("gurobi-javadoc.jar", None),
            ("gurobi.jar", None),
            ("gurobi.py", None),
            ("gurobi110.netstandard20.dll", None),
            ("gurobi110.netstandard20.xml", None),
            ("gurobi_c++md2017.lib", None),
            ("gurobi_c++mdd2017.lib", None),
            ("gurobi_c++mt2017.lib", None),
            ("gurobi_c++mtd2017.lib", None),
            ("rootcert.pem", None),
        ] {
            assert_eq!(
                match_path_for_libname(&re, name.as_ref()).as_deref(),
                expected
            );
        }
    }
}
