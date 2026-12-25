use wdrop_lan::{Network, Status};

#[test]
fn one_interface_option_lists_both_ipv4_subnets_under_the_configured_name() {
    let status = Status {
        selected: Some("en0".into()),
        networks: [1, 2]
            .map(|subnet| Network {
                name: "en0".into(),
                ip: [192, 168, subnet, 5].into(),
                prefix: 24,
            })
            .into(),
        ..Status::default()
    };
    assert_eq!(
        status.interface_options(),
        vec![(
            "en0".into(),
            "en0 · 192.168.1.5 · 192.168.1.0/24, 192.168.2.5 · 192.168.2.0/24".into()
        )]
    );
}

#[test]
fn host_route_interface_is_available_for_selection() {
    let status = Status {
        networks: vec![Network {
            name: "utun3".into(),
            ip: [100, 102, 108, 43].into(),
            prefix: 32,
        }],
        ..Status::default()
    };
    assert_eq!(
        status.interface_options(),
        vec![(
            "utun3".into(),
            "utun3 · 100.102.108.43 · 100.102.108.43/32".into()
        )]
    );
}
