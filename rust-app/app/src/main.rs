#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::{ffi::OsString, path::PathBuf};
use wdrop_ui::LaunchOptions;

fn launch_options(
    args: impl IntoIterator<Item = OsString>,
    default_root: Option<OsString>,
) -> LaunchOptions {
    let mut options = LaunchOptions::default();
    let mut positional = false;
    for argument in args {
        if !positional && argument == "--" {
            positional = true;
        } else if !positional && argument == "--autostart" {
            options.autostart = true;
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
    wdrop_ui::run(launch_options(
        std::env::args_os().skip(1),
        std::env::var_os("WDROP_DATA_DIRECTORY"),
    ));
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
}
