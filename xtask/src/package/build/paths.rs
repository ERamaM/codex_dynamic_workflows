use std::path::Path;

const REPO_TARGET: &str = "/codex-wf/source";
const TARGET_TARGET: &str = "/codex-wf/target";
const CARGO_TARGET: &str = "/codex-wf/cargo-home";
const HOME_TARGET: &str = "/codex-wf/home";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Remap {
    pub(super) from: String,
    pub(super) to: &'static str,
}

pub(super) fn build_remaps(root: &Path, target: &Path) -> Vec<Remap> {
    let cargo_home = std::env::var_os("CARGO_HOME");
    let home = std::env::var_os("HOME");
    let userprofile = std::env::var_os("USERPROFILE");
    remaps_with_env(
        root,
        target,
        cargo_home.as_deref().map(Path::new),
        home.as_deref().map(Path::new),
        userprofile.as_deref().map(Path::new),
    )
}

fn remaps_with_env(
    root: &Path,
    target: &Path,
    cargo_home: Option<&Path>,
    home: Option<&Path>,
    userprofile: Option<&Path>,
) -> Vec<Remap> {
    let mut paths = Vec::new();
    push_path(&mut paths, target, TARGET_TARGET);
    push_path(&mut paths, root, REPO_TARGET);
    if let Some(cargo_home) = cargo_home.filter(|path| !path.as_os_str().is_empty()) {
        push_path(&mut paths, cargo_home, CARGO_TARGET);
    } else {
        for home in [home, userprofile].into_iter().flatten() {
            push_path(&mut paths, &home.join(".cargo"), CARGO_TARGET);
        }
    }
    for home in [home, userprofile].into_iter().flatten() {
        push_path(&mut paths, home, HOME_TARGET);
    }
    paths.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
    let mut remaps: Vec<Remap> = Vec::new();
    for (from, to) in paths {
        if from.is_empty() || from == to || remaps.iter().any(|remap| remap.from == from) {
            continue;
        }
        remaps.push(Remap { from, to });
    }
    remaps
}

fn push_path(remaps: &mut Vec<(String, &'static str)>, path: &Path, to: &'static str) {
    for from in path_variants(path) {
        if from != to {
            remaps.push((from, to));
        }
    }
}

fn path_variants(path: &Path) -> Vec<String> {
    let text = path.to_string_lossy();
    let mut variants = Vec::new();
    for candidate in [
        text.to_string(),
        text.replace('\\', "/"),
        text.replace('/', "\\"),
    ] {
        if !candidate.is_empty() && !variants.contains(&candidate) {
            variants.push(candidate);
        }
    }
    variants
}

pub(super) fn encoded_rustflags(remaps: &[Remap], crt_static: bool) -> String {
    let mut flags = Vec::with_capacity(remaps.len() + if crt_static { 2 } else { 0 });
    if crt_static {
        flags.push("-C".to_string());
        flags.push("target-feature=+crt-static".to_string());
    }
    // rustc uses the last matching prefix. Prefer specific paths over HOME.
    for remap in remaps.iter().rev() {
        flags.push(format!("--remap-path-prefix={}={}", remap.from, remap.to));
    }
    flags.join("\x1f")
}

pub(super) fn musl_cflags(remaps: &[Remap]) -> String {
    let mut flags = Vec::with_capacity(remaps.len() * 2);
    for remap in remaps.iter().filter(|r| r.from.starts_with('/')) {
        flags.push(quote_cflag(&format!(
            "-ffile-prefix-map={}={}",
            remap.from, remap.to
        )));
        flags.push(quote_cflag(&format!(
            "-fmacro-prefix-map={}={}",
            remap.from, remap.to
        )));
    }
    flags.join(" ")
}

// MSVC expands __FILE__ in native dependencies independently of rustc.
pub(super) fn msvc_cflags(remaps: &[Remap]) -> String {
    let mut flags = vec!["/experimental:deterministic".to_string()];
    for remap in remaps {
        flags.push(quote_cflag(&format!(
            "/pathmap:{}={}",
            remap.from, remap.to
        )));
    }
    flags.join(" ")
}

fn quote_cflag(flag: &str) -> String {
    if !flag
        .chars()
        .any(|ch| ch.is_whitespace() || matches!(ch, '"' | '\\'))
    {
        return flag.to_string();
    }
    let mut quoted = String::with_capacity(flag.len() + 2);
    quoted.push('"');
    for ch in flag.chars() {
        if matches!(ch, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

pub(super) fn verify_binary(path: &Path, remaps: &[Remap]) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    if leaked_path(&bytes, remaps) {
        return Err("release binary contains absolute build paths".into());
    }
    Ok(())
}

fn leaked_path(binary: &[u8], remaps: &[Remap]) -> bool {
    remaps.iter().any(|remap| {
        let wide: Vec<_> = remap
            .from
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        [remap.from.as_bytes(), wide.as_slice()]
            .into_iter()
            .any(|needle| {
                !needle.is_empty() && binary.windows(needle.len()).any(|window| window == needle)
            })
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests use synthetic paths and temporary binaries.
mod tests {
    use super::{
        Remap, encoded_rustflags, leaked_path, musl_cflags, path_variants, remaps_with_env,
        verify_binary,
    };
    use std::path::Path;

    #[test]
    fn path_variants_support_spaces_native_and_slash_separators() {
        let windows = path_variants(Path::new(r"C:\Users\Test User\source repo"));
        assert!(
            windows
                .iter()
                .any(|variant| variant == r"C:\Users\Test User\source repo")
        );
        assert!(
            windows
                .iter()
                .any(|variant| variant == "C:/Users/Test User/source repo")
        );

        let unix = path_variants(Path::new("/home/test-user/source repo"));
        assert!(
            unix.iter()
                .any(|variant| variant == "/home/test-user/source repo")
        );
    }

    #[test]
    fn remaps_cover_repo_target_cargo_home_and_home_profiles() {
        let root = Path::new(r"C:\Users\Test User\work repo\source");
        let target = Path::new(r"C:\Build Cache\target with spaces");
        let home = Path::new(r"C:\Users\Test User");
        let profile = Path::new(r"D:\Profiles\Test Profile");
        let remaps = remaps_with_env(root, target, None, Some(home), Some(profile));
        let froms: Vec<_> = remaps.iter().map(|remap| remap.from.as_str()).collect();
        for expected in [
            r"C:\Users\Test User\work repo\source",
            "C:/Users/Test User/work repo/source",
            r"C:\Build Cache\target with spaces",
            "C:/Build Cache/target with spaces",
            r"C:\Users\Test User\.cargo",
            "C:/Users/Test User/.cargo",
            r"D:\Profiles\Test Profile\.cargo",
            "D:/Profiles/Test Profile/.cargo",
            r"C:\Users\Test User",
            "C:/Users/Test User",
            r"D:\Profiles\Test Profile",
            "D:/Profiles/Test Profile",
        ] {
            assert!(froms.contains(&expected), "missing remap for {expected}");
        }

        let explicit = remaps_with_env(
            Path::new("/home/test-user/repo with spaces"),
            Path::new("/tmp/target with spaces"),
            Some(Path::new("/home/test-user/cargo cache")),
            Some(Path::new("/home/test-user")),
            None,
        );
        let froms: Vec<_> = explicit.iter().map(|remap| remap.from.as_str()).collect();
        for expected in [
            "/home/test-user/repo with spaces",
            "/tmp/target with spaces",
            "/home/test-user/cargo cache",
            "/home/test-user",
        ] {
            assert!(froms.contains(&expected), "missing remap for {expected}");
        }
    }

    #[test]
    fn rustflags_use_unit_separator_and_preserve_windows_crt_static() {
        let remaps = vec![Remap {
            from: r"C:\Users\Test User\source repo".to_string(),
            to: "/codex-wf/source",
        }];
        let cflags = super::msvc_cflags(&remaps);
        assert!(cflags.starts_with("/experimental:deterministic "));
        assert!(
            cflags.contains(r#""/pathmap:C:\\Users\\Test User\\source repo=/codex-wf/source""#)
        );
        let flags = encoded_rustflags(&remaps, true);
        let parts: Vec<_> = flags.split('\x1f').collect();
        assert_eq!(
            parts,
            [
                "-C",
                "target-feature=+crt-static",
                r"--remap-path-prefix=C:\Users\Test User\source repo=/codex-wf/source",
            ]
        );

        let musl = encoded_rustflags(&remaps, false);
        assert!(!musl.contains("crt-static"));
        assert_eq!(musl.split('\x1f').count(), 1);
    }

    #[test]
    fn musl_cflags_map_files_and_macros_with_quoted_spaces() {
        let simple = musl_cflags(&[Remap {
            from: "/home/test-user/.cargo".to_string(),
            to: "/codex-wf/cargo-home",
        }]);
        assert_eq!(
            simple,
            "-ffile-prefix-map=/home/test-user/.cargo=/codex-wf/cargo-home -fmacro-prefix-map=/home/test-user/.cargo=/codex-wf/cargo-home"
        );

        let spaced = musl_cflags(&[Remap {
            from: "/home/test-user/source repo".to_string(),
            to: "/codex-wf/source",
        }]);
        assert!(spaced.contains("\"-ffile-prefix-map="));
        assert!(spaced.contains("\"-fmacro-prefix-map="));
        assert!(spaced.contains("/source repo=/codex-wf/source\""));
    }

    #[test]
    fn leak_detection_matches_native_and_slash_forms() {
        let remaps = remaps_with_env(
            Path::new(r"C:\Users\Test User\source repo"),
            Path::new(r"C:\Users\Test User\source repo\target"),
            None,
            Some(Path::new(r"C:\Users\Test User")),
            None,
        );
        for leaked in [
            r"C:\Users\Test User\source repo",
            "C:/Users/Test User/source repo",
            r"C:\Users\Test User",
            "C:/Users/Test User",
        ] {
            let mut binary = b"prefix".to_vec();
            binary.extend_from_slice(leaked.as_bytes());
            binary.extend_from_slice(b"suffix");
            assert!(leaked_path(&binary, &remaps), "did not detect {leaked}");
            let wide: Vec<_> = leaked.encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert!(leaked_path(&wide, &remaps), "did not detect wide path");
        }
        assert!(!leaked_path(b"clean release binary", &remaps));
    }

    #[test]
    fn binary_leak_error_does_not_expose_paths() {
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("codex-wf");
        std::fs::write(&binary, br"prefix C:/Users/Test User/source repo suffix").unwrap();
        let remaps = remaps_with_env(
            Path::new(r"C:\Users\Test User\source repo"),
            Path::new(r"C:\Users\Test User\source repo\target"),
            None,
            Some(Path::new(r"C:\Users\Test User")),
            None,
        );
        let error = verify_binary(&binary, &remaps).unwrap_err();
        assert_eq!(error, "release binary contains absolute build paths");
        assert!(!error.contains("Test User"));
        assert!(!error.contains("source repo"));
    }
}
