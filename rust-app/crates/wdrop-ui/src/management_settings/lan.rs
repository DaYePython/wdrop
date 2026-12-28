use super::*;
use crate::lan::Lan;
use wdrop_lan::{Command, Confirmation, Device, Problem, Status};

impl Form<'_, '_> {
    pub(super) fn lan(&self) -> AnyElement {
        let lan = Lan::for_store(self.manager.settings_database(), self.cx)
            .filter(|_| self.manager.can_write());
        let status = lan.map(|lan| &lan.status);
        let enabled = status.is_some_and(|s| s.enabled);
        let toggle = self.action(
            switch("lan-enabled", enabled),
            lan.is_some(),
            move |_, _, cx| Lan::send(cx, Command::Enable(!enabled)),
        );
        let detail = self.t(
            "Share new non-sensitive text, images and files with paired devices. Copying a shared item in wdrop also updates their clipboard while online.",
        );
        let mut rows =
            vec![self.labeled("network", "Sync on local network", Some(&detail), toggle)];
        if let Some(status) = status {
            if let Some(problem) = status.problem {
                let (icon, message) = match problem {
                    Problem::Network => (
                        "wifi.slash",
                        "Check the selected network, firewall and local network permission.",
                    ),
                    Problem::Pairing => (
                        "exclamationmark.triangle",
                        "Pairing did not complete. Check the other device and try again.",
                    ),
                    Problem::Storage => (
                        "exclamationmark.circle",
                        "Couldn’t read or save device sync information.",
                    ),
                    Problem::Clipboard => (
                        "exclamationmark.circle",
                        "Couldn’t write the shared content to this clipboard.",
                    ),
                };
                let problem = self.problem_row(icon, self.t(message));
                rows.push(
                    motion::enter(icon, motion::FADE, move |amount| {
                        div().opacity(amount).child(problem)
                    })
                    .into_any_element(),
                );
            }
            if enabled {
                rows.push(self.network_picker(status));
                for (index, confirmation) in status.confirmations.iter().enumerate() {
                    rows.push(self.confirm_pairing(index, confirmation));
                }
                if status.devices.is_empty() {
                    rows.push(self.hint_row(
                        self.t("Open Clipboard settings and turn on sync on the other device."),
                    ));
                }
                for (index, device) in status.devices.iter().enumerate() {
                    rows.push(self.device_row(index, device));
                }
            }
        }
        self.section("LAN Sync", rows)
    }

    fn network_picker(&self, status: &Status) -> AnyElement {
        let mut names = vec![None];
        let mut labels = vec![self.t("All interfaces")];
        for (name, label) in status.interface_options() {
            names.push(Some(name));
            labels.push(label);
        }
        let selected = names.iter().position(|value| *value == status.selected);
        let title = status.selected.clone().unwrap_or_else(|| labels[0].clone());
        let (menu, bounds) = controls::track_bounds(menu_button("lan-interface", title, self.dark));
        let picker = self.action_at(menu, true, move |manager, event, window, cx| {
            let names = names.clone();
            manager.show_picker(
                labels.clone(),
                selected,
                controls::picker_origin(&bounds, event, selected),
                window,
                cx,
                move |_, index, cx| {
                    if let Some(name) = names.get(index) {
                        Lan::send(cx, Command::Select(name.clone()));
                    }
                },
            );
        });
        let refresh = self.action(
            button("lan-refresh", self.t("Refresh Devices"), self.dark),
            true,
            |_, _, cx| Lan::send(cx, Command::Refresh),
        );
        let local = format!("{} · {}", self.t("This device"), status.name);
        self.labeled(
            "antenna.radiowaves.left.and.right",
            &local,
            Some(&self.t("Network interface")),
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(picker)
                .child(refresh),
        )
    }

    fn confirm_pairing(&self, index: usize, confirmation: &Confirmation) -> AnyElement {
        let ticket = confirmation.ticket;
        let approve = self.action(
            button(("lan-confirm", index), self.t("Codes Match"), self.dark),
            !confirmation.approved,
            move |_, _, cx| Lan::send(cx, Command::Decide(ticket, true)),
        );
        let reject = self.action(
            button(("lan-reject", index), self.t("Cancel"), self.dark),
            true,
            move |_, _, cx| Lan::send(cx, Command::Decide(ticket, false)),
        );
        let message = if confirmation.approved {
            "Waiting for the other device to confirm…"
        } else {
            "Confirm only if both devices show the same code."
        };
        let title = format!("{} · {}", confirmation.name, confirmation.code);
        let confirmation_row = self.labeled(
            "lock.shield",
            &title,
            Some(&self.t(message)),
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(reject)
                .child(approve),
        );
        let approved = confirmation.approved;
        div()
            .id(ticket)
            .child(motion::animate(
                "pairing",
                approved as u8 as f32,
                motion::FADE,
                move |amount| {
                    div()
                        .opacity(1. - 0.6 * amount * (1. - amount))
                        .child(confirmation_row)
                },
            ))
            .into_any_element()
    }

    fn device_row(&self, index: usize, device: &Device) -> AnyElement {
        let peer = device.key;
        let paired = device.paired;
        let label = if paired { "Unpair" } else { "Pair" };
        let action = self.action(
            button(("lan-device", index), self.t(label), self.dark),
            paired || !device.connecting,
            move |_, _, cx| {
                Lan::send(
                    cx,
                    if paired {
                        Command::Unpair(peer)
                    } else {
                        Command::Pair(peer)
                    },
                )
            },
        );
        let mut detail = vec![self.t(if paired { "Paired" } else { "Not paired" })];
        if let Some((network, ip)) = &device.route {
            let state = if device.connected {
                "Connected"
            } else if device.connecting {
                "Connecting…"
            } else {
                "Online"
            };
            detail.extend([
                self.t(state),
                ip.to_string(),
                network.name.clone(),
                network.subnet(),
            ]);
        } else {
            detail.push(self.t("Offline"));
        }
        let icon = device_icon(device);
        let row = self.labeled(icon, &device.name, Some(&detail.join(" · ")), action);
        let id = gpui::SharedString::from(format!("lan-{peer:?}"));
        let state = (
            paired,
            device.connected,
            device.connecting,
            device.route.is_some(),
        );
        div()
            .id(id)
            .child(motion::enter(
                gpui::SharedString::from(format!("device-{state:?}")),
                motion::FADE,
                move |amount| {
                    div()
                        .relative()
                        .opacity(amount)
                        .top(px(motion::distance(3. * (1. - amount))))
                        .child(row)
                },
            ))
            .into_any_element()
    }

    fn problem_row(&self, icon: &'static str, message: String) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .w(px(26.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(tinted_symbol(icon, rgb(0xe54842), 15.)),
            )
            .child(error_text(message))
            .into_any_element()
    }

    fn hint_row(&self, message: String) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .w(px(26.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(tinted_symbol(
                        "info.circle",
                        secondary_text_color(self.dark),
                        14.,
                    )),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(secondary_text_color(self.dark))
                    .child(message),
            )
            .into_any_element()
    }
}

fn device_icon(device: &Device) -> &'static str {
    let name = device.name.to_lowercase();
    if name.contains("iphone") || name.contains("ipad") {
        "iphone"
    } else if name.contains("macbook") || name.contains("laptop") {
        "laptopcomputer"
    } else {
        "desktopcomputer"
    }
}
