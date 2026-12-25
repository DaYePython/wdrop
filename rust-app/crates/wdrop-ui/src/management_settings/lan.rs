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
            "Share new non-sensitive text with paired devices. Copying a shared item in wdrop also updates their clipboard while online.",
        );
        let mut rows = vec![row(
            &self.t("Sync on local network"),
            Some(&detail),
            toggle,
            self.dark,
        )];
        if let Some(status) = status {
            if let Some(problem) = status.problem {
                let message = match problem {
                    Problem::Network => {
                        "Check the selected network, firewall and local network permission."
                    }
                    Problem::Pairing => {
                        "Pairing did not complete. Check the other device and try again."
                    }
                    Problem::Storage => "Couldn’t read or save device sync information.",
                    Problem::Clipboard => "Couldn’t write the shared text to this clipboard.",
                };
                rows.push(error_text(self.t(message)));
            }
            if enabled {
                rows.push(self.network_picker(status));
                for (index, confirmation) in status.confirmations.iter().enumerate() {
                    rows.push(self.confirm_pairing(index, confirmation));
                }
                if status.devices.is_empty() {
                    rows.push(
                        div()
                            .text_color(secondary_text_color(self.dark))
                            .child(
                                self.t(
                                    "Open Clipboard settings and turn on sync on the other device.",
                                ),
                            )
                            .into_any_element(),
                    );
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
        for network in &status.networks {
            if names.last().and_then(Option::as_ref) == Some(&network.name) {
                continue;
            }
            names.push(Some(network.name.clone()));
            labels.push(format!(
                "{} · {} · {}",
                network.name,
                network.ip,
                network.subnet()
            ));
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
        row(
            &local,
            Some(&self.t("Network interface")),
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(picker)
                .child(refresh),
            self.dark,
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
        row(
            &title,
            Some(&self.t(message)),
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(reject)
                .child(approve),
            self.dark,
        )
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
        row(&device.name, Some(&detail.join(" · ")), action, self.dark)
    }
}
