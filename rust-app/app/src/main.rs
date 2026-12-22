#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::{ffi::OsString, path::PathBuf};
use wdrop_domain::Zone;
use wdrop_platform::SendToRequest;
use wdrop_ui::LaunchOptions;

fn launch_options(
    args: impl IntoIterator<Item = OsString>,
    default_root: Option<OsString>,
) -> LaunchOptions {
    launch_options_for(args, default_root, cfg!(target_os = "macos"))
}

fn launch_options_for(
    args: impl IntoIterator<Item = OsString>,
    default_root: Option<OsString>,
    macos: bool,
) -> LaunchOptions {
    let mut options = LaunchOptions::default();
    let mut positional = false;
    let mut iter = args.into_iter().peekable();
    while let Some(argument) = iter.next() {
        let bytes = argument.as_encoded_bytes();
        if !positional && bytes == b"--" {
            positional = true;
        } else if !positional && bytes == b"--autostart" {
            options.autostart = true;
        } else if !positional && bytes == b"--send-to" {
            let Some(zone) = iter.next() else { continue };
            let zone = match zone.as_encoded_bytes() {
                b"library" => Zone::Library,
                b"shelf" => Zone::Shelf,
                _ => continue,
            };
            let paths = iter.map(PathBuf::from).collect::<Vec<_>>();
            if !paths.is_empty() {
                options.send_to = Some(SendToRequest { zone, paths });
            }
            break;
        } else if !positional && bytes.starts_with(b"--") {
            continue;
        } else if !positional && macos && bytes.starts_with(b"-") && bytes.len() > 1 {
            if !bytes.starts_with(b"-psn_")
                && iter
                    .peek()
                    .is_some_and(|next| !next.as_encoded_bytes().starts_with(b"--"))
            {
                iter.next();
            }
        } else if options.data_directory.is_none() {
            options.data_directory = Some(PathBuf::from(argument));
        }
    }
    options.data_directory = options
        .data_directory
        .or_else(|| default_root.map(PathBuf::from));
    options
}

fn main() {
    let options = launch_options(
        std::env::args_os().skip(1),
        std::env::var_os("WDROP_DATA_DIRECTORY"),
    );
    #[cfg(windows)]
    if let Some(request) = &options.send_to {
        if wdrop_platform::forward_send_to(request) {
            return;
        }
    }
    wdrop_ui::run(options);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_uses_the_writable_store_by_default() {
        let options = launch_options(["--autostart".into()], None);
        assert!(options.autostart);
        assert!(options.data_directory.is_none());
        assert!(!launch_options([], None).autostart);
    }

    #[test]
    fn send_to_parses_zone_and_all_paths() {
        let options = launch_options(
            ["--send-to", "library", "C:\\one.txt", "C:\\two.txt"].map(OsString::from),
            None,
        );
        let request = options.send_to.unwrap();
        assert_eq!(request.zone, Zone::Library);
        assert_eq!(request.paths.len(), 2);
    }

    #[test]
    fn explicit_directory_precedes_environment_in_both_modes() {
        for args in [["--autostart", "目录"], ["目录", "--autostart"]] {
            let options = launch_options(args.map(OsString::from), Some("env".into()));
            assert!(options.autostart);
            assert_eq!(options.data_directory, Some("目录".into()));
        }
        let options = launch_options(["--autostart".into()], Some("env".into()));
        assert_eq!(options.data_directory, Some("env".into()));
        let options = launch_options(["--".into(), "--autostart".into()], None);
        assert_eq!(options.data_directory, Some("--autostart".into()));
        assert!(!options.autostart);
    }

    #[test]
    fn macos_system_and_user_defaults_flags_do_not_shadow_the_store() {
        let options = launch_options_for(
            ["-psn_0_42", "-AppleLanguages", "(zh-Hans)"].map(OsString::from),
            Some("env-store".into()),
            true,
        );
        assert!(!options.autostart);
        assert_eq!(options.data_directory, Some("env-store".into()));

        let options = launch_options_for(
            [
                "-sheet.cardSize",
                "small",
                "--autostart",
                "/tmp/copied-store",
            ]
            .map(OsString::from),
            Some("env-store".into()),
            true,
        );
        assert!(options.autostart);
        assert_eq!(options.data_directory, Some("/tmp/copied-store".into()));

        let options = launch_options_for(
            ["--unknown-flag", "--", "-literal-dir"].map(OsString::from),
            None,
            true,
        );
        assert_eq!(options.data_directory, Some("-literal-dir".into()));
    }
}
