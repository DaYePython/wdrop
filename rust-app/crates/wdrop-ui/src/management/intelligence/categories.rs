use super::super::{Confirmation, ConfirmationAction};
use super::*;
use wdrop_domain::BUILT_IN;
use wdrop_platform::CAPABILITIES;

pub(super) fn sections(form: &Form) -> Vec<AnyElement> {
    let state = &form.m.intelligence;
    let catalog = &state.catalog;
    let mut custom = Vec::new();
    if catalog.custom.is_empty() {
        custom.push(form.row("No custom categories yet", None, div()));
    }
    for (i, category) in catalog.custom.iter().enumerate() {
        let key = &category.key;
        custom.push(entry(form, i, key, Some(&category.description), true));
        if let Some((deleting, n)) = &state.pending_delete
            && deleting == key
        {
            let detail = form
                .t("%lld items lose this category. The items themselves aren't deleted.")
                .replace("%lld", &n.to_string());
            let actions = controls()
                .child(form.button("keep-category", "Cancel", true, |m, _| {
                    m.intelligence.pending_delete = None
                }))
                .child(form.button("confirm-delete-category", "Delete", true, delete));
            custom.push(form.row("Delete This Category?", Some(&detail), actions));
        }
    }
    let mut built_in = Vec::new();
    for (i, &(key, _, _)) in BUILT_IN.iter().enumerate() {
        if key == "other" {
            built_in.push(row(
                &catalog.name(key, form.m.chinese),
                None,
                form.t("Always on"),
                form.dark,
            ));
        } else {
            let note = catalog::manual_only(key).then(|| form.t("Manual only"));
            built_in.push(entry(
                form,
                i + catalog.custom.len(),
                key,
                note.as_deref(),
                false,
            ));
        }
    }
    let add = form
        .button(
            "add-category",
            "Add Category",
            catalog.can_add(),
            |m, cx| edit(m, None, cx),
        )
        .into_any_element();
    vec![
        suggestions::section(form),
        form.section_with(
            "Your Categories",
            custom,
            Some(add),
            Some(form.footer(form.t(
                "After changing the list, use Recategorize in Smart Categories to update existing items.",
            ))),
        ),
        form.section("Built-In Categories", built_in),
    ]
}

fn entry(form: &Form, index: usize, key: &str, detail: Option<&str>, custom: bool) -> AnyElement {
    let catalog = &form.m.intelligence.catalog;
    let edit_key = key.to_owned();
    let mut actions = controls().child(form.action(
        icon_button(("edit-category", index), "pencil", form.dark),
        true,
        move |m, cx| edit(m, Some(edit_key.clone()), cx),
    ));
    if custom {
        let delete_key = key.to_owned();
        actions = actions.child(form.button(
            ("delete-category", index),
            "Delete",
            true,
            move |m, cx| match db::count(&m.database, Some(&delete_key)) {
                Ok(count) => {
                    m.confirmation = Some(Confirmation {
                        title: m.t("Delete This Category?"),
                        message: m
                            .t("%lld items lose this category. The items themselves aren't deleted.")
                            .replace("%lld", &count.to_string()),
                        confirm_title: m.t("Delete"),
                        action: ConfirmationAction::DeleteCategory(delete_key.clone()),
                    });
                    cx.notify();
                }
                Err(_) => m.intelligence.error = Some(Failure::Storage.message(m.chinese)),
            },
        ));
    }
    let toggle_key = key.to_owned();
    actions = actions.child(form.action(
        switch(("category", index), catalog.enabled(key)),
        true,
        move |m, cx| {
            m.intelligence.catalog.toggle(&toggle_key);
            commit(m, cx);
        },
    ));
    row(
        &catalog.name(key, form.m.chinese),
        detail,
        actions,
        form.dark,
    )
}

fn edit(m: &mut ManagementWindow, key: Option<String>, cx: &mut Cx) {
    let catalog = &m.intelligence.catalog;
    let revision = m.intelligence.revision;
    let custom = catalog
        .custom
        .iter()
        .find(|item| Some(&item.key) == key.as_ref());
    let built_in = key.is_some() && custom.is_none();
    let name = custom
        .map(|c| &c.name)
        .or_else(|| key.as_ref().and_then(|k| catalog.renamed.get(k)))
        .cloned()
        .unwrap_or_default();
    let description = custom.map(|c| c.description.clone()).unwrap_or_default();

    let chinese = m.chinese;
    if !CAPABILITIES.native_dialogs.available() {
        let modal_title = if key.is_none() {
            m.t("Add Category")
        } else {
            m.t("Name")
        };
        let name_hint = if built_in {
            m.t("Leave empty to use the default name.")
        } else {
            m.t("Name")
        };
        let secondary = (!built_in).then(|| {
            (
                m.t("Description"),
                m.t("Describe what belongs here in English. The service uses this to decide."),
                description.clone(),
            )
        });
        let key_clone = key.clone();
        m.open_text_prompt(
            modal_title,
            name_hint,
            name,
            false,
            secondary,
            Box::new(move |m, raw_name, raw_desc, cx| {
                apply_category_edit(
                    m,
                    revision,
                    key_clone.clone(),
                    built_in,
                    raw_name.trim(),
                    raw_desc.unwrap_or_default().trim(),
                    chinese,
                    cx,
                );
            }),
            cx,
        );
        return;
    }

    let title = if built_in {
        format!(
            "{} · {}",
            m.t("Name"),
            m.t("Leave empty to use the default name.")
        )
    } else {
        m.t("Name")
    };
    let help = format!(
        "{} · {}",
        m.t("Description"),
        m.t("Describe what belongs here in English. The service uses this to decide.")
    );
    cx.spawn(async move |weak, cx| {
        let Some(name) = Platform::prompt_text(&title, &name, false, chinese).await else {
            return;
        };
        let name = name.trim().to_owned();
        let description = if built_in || name.is_empty() {
            String::new()
        } else {
            let Some(value) = Platform::prompt_text(&help, &description, false, chinese).await
            else {
                return;
            };
            value.trim().to_owned()
        };
        let _ = weak.update(cx, |m, cx| {
            apply_category_edit(m, revision, key, built_in, &name, &description, chinese, cx);
        });
    })
    .detach();
}

#[allow(clippy::too_many_arguments)]
fn apply_category_edit(
    m: &mut ManagementWindow,
    revision: u64,
    key: Option<String>,
    built_in: bool,
    name: &str,
    description: &str,
    chinese: bool,
    cx: &mut Cx,
) {
    if !m.writable || revision != m.intelligence.revision {
        return;
    }
    if !built_in && (name.is_empty() || description.is_empty()) {
        m.intelligence.error = Some(
            if chinese {
                "请输入名称和描述。"
            } else {
                "Enter a name and description."
            }
            .into(),
        );
        cx.notify();
        return;
    }
    let catalog = &mut m.intelligence.catalog;
    match key {
        None => {
            catalog.add(name, description, description);
        }
        Some(key) if built_in => {
            catalog.rename_builtin(&key, name);
        }
        Some(key) => {
            catalog.update_custom(&key, name, description);
        }
    }
    commit(m, cx);
}

fn delete(m: &mut ManagementWindow, cx: &mut Cx) {
    let Some((key, _)) = m.intelligence.pending_delete.take() else {
        return;
    };
    if db::clear(&m.database, Some(&key)).is_err() {
        m.intelligence.error = Some(Failure::Storage.message(m.chinese));
        return;
    }
    m.intelligence.catalog.remove_custom(&key);
    commit(m, cx);
}

pub(super) fn delete_key(m: &mut ManagementWindow, key: String, cx: &mut Cx) {
    if db::clear(&m.database, Some(&key)).is_err() {
        m.intelligence.error = Some(Failure::Storage.message(m.chinese));
        return;
    }
    m.intelligence.catalog.remove_custom(&key);
    commit(m, cx);
}

pub(super) fn commit(m: &mut ManagementWindow, cx: &mut Cx) {
    m.intelligence.catalog.save();
    m.intelligence.pending_delete = None;
    m.intelligence.changed();
    queue::invalidate();
    m.refresh(cx);
    cx.notify();
}
