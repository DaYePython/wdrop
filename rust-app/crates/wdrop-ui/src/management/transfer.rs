use super::*;
use crate::storage::{ActiveStore, error_text};
use wdrop_persistence::{
    backup::{self, Cancellation, Result, SecretString, TransferError},
    location::Change,
};

#[derive(Default)]
pub(crate) struct Transfer {
    pub encrypted: bool,
    pub progress: Option<String>,
    pub cancel: Option<Cancellation>,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }
}

enum Outcome {
    Exported(PathBuf),
    Confirm(Change),
    Unlock(PathBuf, Option<TransferError>),
}

impl ManagementWindow {
    fn paths(&self) -> AppPaths {
        AppPaths {
            root: self.database.parent().unwrap_or(Path::new(".")).to_owned(),
        }
    }

    fn run_transfer(
        &mut self,
        label: &str,
        work: impl FnOnce(Cancellation) -> Result<Outcome> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.storage_busy {
            return;
        }
        self.storage_busy = true;
        self.transfer.progress = Some(self.t(label));
        let cancel = Cancellation::default();
        self.transfer.cancel = Some(cancel.clone());
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx.background_spawn(async move { work(cancel) }).await;
            let _ = weak.update(cx, |manager, cx| {
                manager.storage_busy = false;
                manager.transfer.cancel = None;
                manager.transfer.progress = None;
                match result {
                    Ok(Outcome::Exported(path)) => {
                        manager.transfer.progress =
                            Some(format!("{} {}", manager.t("Backup saved."), path.display()));
                    }
                    Ok(Outcome::Confirm(change)) => manager.confirm_change(change),
                    Ok(Outcome::Unlock(path, error)) => {
                        let feedback = error
                            .as_ref()
                            .map(|error| error_text(error, manager.chinese));
                        manager.passphrase(path, false, feedback, cx);
                    }
                    Err(error) => {
                        manager.transfer.progress = Some(error_text(&error, manager.chinese))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn pick_storage_path(&mut self, folder: bool, cx: &mut Context<Self>) {
        if !self.writable || self.storage_busy {
            return;
        }
        let choose = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |weak, cx| {
            let selected = choose.await;
            let _ = weak.update(cx, |manager, cx| match selected {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(path) = paths.pop() {
                        if folder {
                            manager.change_folder(Some(path), cx);
                        } else {
                            manager.import_backup(path, None, cx);
                        }
                    }
                }
                Ok(Ok(None)) => {}
                _ => manager.show_notice(manager.t("Couldn’t open the file picker."), cx),
            });
        })
        .detach();
    }

    pub(crate) fn change_folder(&mut self, target: Option<PathBuf>, cx: &mut Context<Self>) {
        if !self.writable {
            return;
        }
        let Some(active) = cx.try_global::<ActiveStore>() else {
            return;
        };
        let locations = active.locations.clone();
        let paths = self.paths();
        self.run_transfer(
            "Checking data folder…",
            move |cancel| {
                let destination = match target {
                    Some(target) => target,
                    None => locations.default_folder()?,
                };
                let change = locations.plan(&paths, &destination)?;
                cancel.check()?;
                Ok(Outcome::Confirm(change))
            },
            cx,
        );
    }

    pub(crate) fn previous_library(&mut self, cx: &mut Context<Self>) {
        if !self.writable {
            return;
        }
        let Some(active) = cx.try_global::<ActiveStore>() else {
            return;
        };
        let locations = active.locations.clone();
        let paths = self.paths();
        self.run_transfer(
            "Checking data folder…",
            move |cancel| {
                let change = locations.prepare_rollback(&paths)?;
                cancel.check()?;
                Ok(Outcome::Confirm(change))
            },
            cx,
        );
    }

    pub(crate) fn export_backup(&mut self, cx: &mut Context<Self>) {
        if self.storage_busy {
            return;
        }
        let directory = std::env::home_dir().unwrap_or_else(std::env::temp_dir);
        let suggested = chrono::Local::now()
            .format("wdrop-%Y%m%d-%H%M%S.wdropbackup")
            .to_string();
        let save = cx.prompt_for_new_path(&directory, Some(&suggested));
        let encrypted = self.transfer.encrypted;
        cx.spawn(async move |weak, cx| {
            let path = save.await;
            let _ = weak.update(cx, |manager, cx| match path {
                Ok(Ok(Some(mut destination))) => {
                    if destination.extension().is_none() {
                        destination.set_extension("wdropbackup");
                        if destination.exists() {
                            manager.show_notice(manager.t("A backup with that name already exists. Choose another name or select the existing file to replace it."), cx);
                            return;
                        }
                    }
                    if !destination.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wdropbackup")) {
                        manager.show_notice(manager.t("Use the .wdropbackup extension."), cx);
                    } else if encrypted {
                        manager.passphrase(destination, true, None, cx);
                    } else {
                        manager.write_backup(destination, None, cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => manager.show_notice(manager.t("Couldn’t open the file picker."), cx),
            });
        }).detach();
    }

    fn passphrase(
        &mut self,
        path: PathBuf,
        export: bool,
        feedback: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let confirm = export.then(|| text_prompt::Field {
            kind: text_prompt::FieldKind::Secure,
            ..text_prompt::Field::text(self.t("Confirm Passphrase"), String::new())
        });
        self.open_text_prompt(
            text_prompt::Form {
                title: self.t(if export {
                    "Encrypt Backup"
                } else {
                    "Unlock Backup"
                }),
                message: feedback.unwrap_or_else(|| {
                    self.t(if export {
                        "Keep this passphrase. You’ll need it to restore your backup."
                    } else {
                        "Enter the backup passphrase."
                    })
                }),
                primary: text_prompt::Field {
                    kind: text_prompt::FieldKind::Secure,
                    ..text_prompt::Field::text(self.t("Passphrase"), String::new())
                },
                secondary: confirm,
                confirm: self.t("Save"),
            },
            Box::new(move |manager, password, confirmation, cx| {
                if password.is_empty() || export && confirmation.as_deref() != Some(&password) {
                    let message = manager.t(if export {
                        "Enter a non-empty passphrase and make sure both entries match."
                    } else {
                        "Enter a passphrase."
                    });
                    manager.passphrase(path, export, Some(message), cx);
                    return;
                }
                let secret = Some(SecretString::from(password));
                if export {
                    manager.write_backup(path, secret, cx);
                } else {
                    manager.import_backup(path, secret, cx);
                }
            }),
            cx,
        );
        if let Some(prompt) = &mut self.text_prompt {
            prompt.allow_read_only = export;
        }
    }

    fn write_backup(
        &mut self,
        path: PathBuf,
        password: Option<SecretString>,
        cx: &mut Context<Self>,
    ) {
        let paths = self.paths();
        let writable = self.writable;
        self.run_transfer(
            "Exporting library…",
            move |cancel| {
                backup::export(&paths, writable, &path, password, &cancel)?;
                Ok(Outcome::Exported(path))
            },
            cx,
        );
    }

    fn import_backup(
        &mut self,
        path: PathBuf,
        password: Option<SecretString>,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.storage_busy {
            return;
        }
        let paths = self.paths();
        self.run_transfer(
            "Verifying backup…",
            move |cancel| match backup::prepare_restore(&paths, &path, password, &cancel) {
                Ok(prepared) => Ok(Outcome::Confirm(Change::Restore(prepared))),
                Err(TransferError::Locked) => Ok(Outcome::Unlock(path, None)),
                Err(error @ TransferError::Decryption) => Ok(Outcome::Unlock(path, Some(error))),
                Err(error) => Err(error),
            },
            cx,
        );
    }

    fn confirm_change(&mut self, change: Change) {
        let (title, message) = match &change {
            Change::Location { destination, copy } => {
                let title = if *copy {
                    "Copy library to this folder?"
                } else {
                    "Switch to this library?"
                };
                (
                    title,
                    format!(
                        "{}\n{}",
                        destination.display(),
                        self.t("Your current library will stay in its original folder.")
                    ),
                )
            }
            Change::Restore(prepared) => {
                let summary = &prepared.summary;
                let detail = self
                    .t("%@ · %lld items · %size")
                    .replace(
                        "%@",
                        &summary
                            .created
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string(),
                    )
                    .replace("%lld", &summary.items.to_string())
                    .replace(
                        "%size",
                        &cards::file_size(summary.bytes as i64, self.chinese),
                    );
                ("Replace the current library?", format!("{detail}\n{}", self.t("The current library will be kept in SetAside for recovery. Agent Access and local network sync will be paused.")))
            }
        };
        self.confirmation = Some(Confirmation {
            title: self.t(title),
            message,
            confirm_title: self.t("Apply and Restart"),
            action: ConfirmationAction::ChangeStore(change),
        });
    }

    pub(super) fn schedule_change(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.storage_busy || !self.writable {
            return;
        }
        let Some(active) = cx.try_global::<ActiveStore>() else {
            return;
        };
        let locations = active.locations.clone();
        let paths = self.paths();
        let Some(handle) = cx.try_global::<Runtime>().map(|runtime| runtime.0) else {
            return;
        };
        let Ok((paused, drained)) = handle.update(cx, |sheet, _, cx| {
            let paused = sheet.manually_paused();
            if !paused {
                sheet.pause(None, cx);
            }
            (paused, sheet.drain_recorder(cx))
        }) else {
            return;
        };
        self.storage_busy = true;
        self.transfer.progress = Some(self.t("Saving changes before restart…"));
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = match drained.recv().await {
                Ok(Ok(())) => {
                    cx.background_spawn(async move { locations.schedule(&paths, change) })
                        .await
                }
                _ => Err(TransferError::Busy),
            };
            if let Err(error) = result {
                if !paused {
                    let _ = handle.update(cx, |sheet, _, cx| sheet.resume(cx));
                }
                let _ = weak.update(cx, |manager, cx| {
                    manager.storage_busy = false;
                    manager.transfer.progress = Some(error_text(&error, manager.chinese));
                    cx.notify();
                });
            } else {
                let _ = cx.update(|cx| cx.restart());
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext};

    #[gpui::test]
    fn changing_folders_flushes_pending_captures_before_restart(cx: &mut TestAppContext) {
        use wdrop_persistence::{
            ClipboardQueue, DatabaseReader, PendingClipboardCapture, Representation,
            location::Locations,
        };

        let dir = tempfile::tempdir().unwrap();
        let locations = Locations::new(
            dir.path().join("user/wdrop"),
            &dir.path().join("app/wdrop"),
            dir.path().join("location.json"),
        )
        .unwrap();
        let paths = locations.open(|| Ok(())).unwrap().paths;
        let target = dir.path().join("新资料库");
        std::fs::create_dir(&target).unwrap();
        let (sheet, _) = cx.add_window_view(|window, cx| {
            let mut sheet = SheetWindow::new(
                paths.database(),
                Zone::Clipboard,
                SheetCardSize::Medium,
                false,
                window,
                cx,
            );
            sheet.writable = true;
            sheet.apply_preferences(Default::default(), cx);
            sheet
        });
        let handle = cx.windows()[0].downcast::<SheetWindow>().unwrap();
        cx.update(|app| {
            app.set_global(Runtime(handle));
            app.set_global(ActiveStore {
                locations: locations.clone(),
                notice: None,
                previous: None,
            });
        });
        let (manager, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(
                paths.database(),
                true,
                true,
                Destination::Storage,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        manager.update(cx, |manager, cx| {
            manager.change_folder(Some(target.clone()), cx)
        });
        cx.run_until_parked();
        assert!(!locations.has_pending());
        let queue = ClipboardQueue::new(paths.clone());
        queue
            .enqueue(PendingClipboardCapture {
                capture_id: uuid::Uuid::new_v4(),
                captured_at: Utc::now(),
                formats: vec![Representation::plain_text("last capture")],
                file_paths: vec![],
                source_app: None,
                source_app_name: None,
                allow_external_processing: true,
            })
            .unwrap();
        manager.update(cx, |manager, cx| manager.resolve_confirmation(true, cx));
        cx.run_until_parked();
        assert!(sheet.read_with(cx, |sheet, _| sheet.manually_paused()));
        assert!(queue.is_empty().unwrap());
        assert!(locations.has_pending());
        assert!(!target.join("wdrop.sqlite").exists());
        let opened = locations.open(|| Ok(())).unwrap();
        assert_eq!(opened.paths.root, target.canonicalize().unwrap());
        for database in [paths.database(), opened.paths.database()] {
            let reader = DatabaseReader::open(&database).unwrap();
            assert_eq!(
                reader
                    .search_items("clipboard", "last capture", 5)
                    .unwrap()
                    .len(),
                1
            );
        }
    }

    #[gpui::test]
    fn storage_form_exports_read_only_copies_and_confirms_restore(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("source/wdrop.sqlite");
        DatabaseWriter::open(&database)
            .unwrap()
            .add_text("Library entry", None)
            .unwrap();
        let destination = directory.path().join("test.wdropbackup");
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(
                database.clone(),
                false,
                true,
                Destination::Storage,
                window,
                cx,
            )
        });
        cx.simulate_resize(size(px(1040.), px(680.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("change-data").is_none());
        let export = cx.debug_bounds("export-backup").unwrap();
        cx.simulate_click(export.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(destination.clone()));
        cx.run_until_parked();
        assert!(destination.is_file());
        view.update(cx, |manager, cx| {
            manager.import_backup(destination.clone(), None, cx)
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |manager, _| manager.confirmation.is_none()));
        view.update(cx, |manager, cx| {
            manager.writable = true;
            manager.import_backup(destination.clone(), None, cx);
        });
        cx.run_until_parked();
        view.update(cx, |manager, cx| {
            assert!(matches!(
                manager.confirmation.as_ref().map(|item| &item.action),
                Some(ConfirmationAction::ChangeStore(Change::Restore(_)))
            ));
            manager.resolve_confirmation(false, cx);
        });
        assert!(
            !std::fs::read_dir(database.parent().unwrap())
                .unwrap()
                .any(|entry| entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".writing"))
        );
    }

    #[gpui::test]
    fn encrypted_backup_accepts_keyboard_input_and_retries_unlock_in_place(
        cx: &mut TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("store/wdrop.sqlite");
        DatabaseWriter::open(&database)
            .unwrap()
            .add_text("Backup entry", None)
            .unwrap();
        let destination = directory.path().join("加密备份.wdropbackup");
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, false, true, Destination::Storage, window, cx)
        });
        cx.simulate_resize(size(px(960.), px(640.)));
        cx.run_until_parked();
        for name in ["encrypt-backup", "export-backup"] {
            let control = cx.debug_bounds(name).unwrap();
            cx.simulate_click(control.center(), Modifiers::none());
            cx.run_until_parked();
        }
        cx.simulate_new_path_selection(|_| Some(destination.clone()));
        cx.run_until_parked();
        cx.simulate_input(" 密码 123 ");
        cx.simulate_keystrokes("tab");
        cx.simulate_input(" 密码 123 ");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(destination.is_file());
        view.update(cx, |manager, cx| {
            manager.writable = true;
            manager.import_backup(destination, None, cx);
        });
        cx.run_until_parked();
        cx.simulate_input("incorrect");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |manager, cx| {
            assert!(manager.confirmation.is_none());
            let prompt = manager.text_prompt.as_ref().unwrap();
            assert!(prompt.form.primary_input().read(cx).text().is_empty());
            assert_eq!(
                prompt.form.message(),
                manager.t("Incorrect passphrase or damaged backup.")
            );
        });
        cx.simulate_input(" 密码 123 ");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |manager, _| {
            assert!(manager.text_prompt.is_none());
            assert!(matches!(manager.confirmation.as_ref().map(|item| &item.action),
                Some(ConfirmationAction::ChangeStore(Change::Restore(prepared))) if prepared.summary.items == 1));
        });
    }

    #[gpui::test]
    fn encrypted_export_rejects_mismatch_and_clears_cancelled_prompt(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("store/wdrop.sqlite");
        DatabaseWriter::open(&database).unwrap();
        let destination = directory.path().join("secret.wdropbackup");
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, false, Destination::Storage, window, cx)
        });
        cx.simulate_resize(size(px(760.), px(480.)));
        cx.run_until_parked();
        for name in ["encrypt-backup", "export-backup"] {
            let control = cx.debug_bounds(name).unwrap();
            cx.simulate_click(control.center(), Modifiers::none());
            cx.run_until_parked();
        }
        cx.simulate_new_path_selection(|_| Some(destination.clone()));
        cx.run_until_parked();
        let (first, second) = view.read_with(cx, |manager, _| {
            let form = &manager.text_prompt.as_ref().unwrap().form;
            (
                form.primary_input().clone(),
                form.secondary_input().unwrap().clone(),
            )
        });
        cx.simulate_input("one");
        cx.simulate_keystrokes("enter tab");
        cx.simulate_input("two");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let retry = view.read_with(cx, |manager, cx| {
            assert!(first.read(cx).text().is_empty());
            assert!(second.read(cx).text().is_empty());
            let retry = manager
                .text_prompt
                .as_ref()
                .unwrap()
                .form
                .primary_input()
                .clone();
            assert!(retry.read(cx).text().is_empty());
            retry
        });
        cx.simulate_input("cancelled");
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |manager, cx| {
            assert!(retry.read(cx).text().is_empty());
            assert!(manager.text_prompt.is_none());
        });
        assert!(!destination.exists());
    }
}
