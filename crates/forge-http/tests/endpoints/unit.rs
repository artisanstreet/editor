use super::*;

fn interface(name: &str, address: &str) -> Interface {
    Interface {
        name: name.to_owned(),
        address: address.parse().expect("test address parses"),
    }
}

fn endpoint(kind: EndpointKind, address: &str) -> Endpoint {
    Endpoint {
        kind,
        address: address.parse().expect("test address parses"),
        port: 47_910,
    }
}

#[test]
fn a_windows_desktop_with_wsl_and_tailscale_publishes_its_lan_and_tailnet_addresses() {
    let interfaces = [
        interface("Loopback Pseudo-Interface 1", "127.0.0.1"),
        interface("Ethernet", "192.168.0.49"),
        interface("Ethernet", "fe80::1c2b:3a4d:5e6f:7081"),
        interface("vEthernet (WSL (Hyper-V firewall))", "172.29.48.1"),
        interface("vEthernet (Default Switch)", "172.17.160.1"),
        interface("Tailscale", "100.101.102.103"),
        interface("Tailscale", "fd7a:115c:a1e0::3b01:6667"),
    ];

    assert_eq!(
        classify(&interfaces, Stack::Dual, 47_910),
        [
            endpoint(EndpointKind::Lan, "192.168.0.49"),
            endpoint(EndpointKind::Overlay, "100.101.102.103"),
            endpoint(EndpointKind::Overlay, "fd7a:115c:a1e0::3b01:6667"),
        ]
    );
}

#[test]
fn a_linux_server_skips_container_bridges_and_publishes_its_public_addresses() {
    let interfaces = [
        interface("lo", "127.0.0.1"),
        interface("lo", "::1"),
        interface("eth0", "203.0.114.7"),
        interface("eth0", "2a01:4f8:c010:1::7"),
        interface("eth0", "169.254.10.20"),
        interface("docker0", "172.17.0.1"),
        interface("br-5f2c1a", "172.18.0.1"),
        interface("veth12ab", "fe80::4c1:2ff:fe03:405"),
        interface("virbr0", "192.168.122.1"),
    ];

    assert_eq!(
        classify(&interfaces, Stack::Dual, 47_910),
        [
            endpoint(EndpointKind::Public, "203.0.114.7"),
            endpoint(EndpointKind::Public, "2a01:4f8:c010:1::7"),
        ]
    );
}

#[test]
fn a_mac_on_wifi_with_a_wireguard_tunnel_and_a_fly_private_network() {
    let interfaces = [
        interface("en0", "10.0.0.12"),
        interface("en0", "fd12:3456:789a:1::12"),
        interface("utun4", "10.64.0.2"),
        interface("en1", "fdaa:0:1a2b:a7b:9c:1:2:3"),
    ];

    assert_eq!(
        classify(&interfaces, Stack::Dual, 47_910),
        [
            endpoint(EndpointKind::Lan, "10.0.0.12"),
            endpoint(EndpointKind::Lan, "fd12:3456:789a:1::12"),
            endpoint(EndpointKind::Overlay, "10.64.0.2"),
            endpoint(EndpointKind::Overlay, "fdaa:0:1a2b:a7b:9c:1:2:3"),
        ]
    );
}

#[test]
fn an_ipv4_only_listener_publishes_no_ipv6_addresses() {
    let interfaces = [
        interface("eth0", "192.168.1.20"),
        interface("eth0", "2001:db9:1::20"),
        interface("eth0", "fd00::20"),
    ];

    assert_eq!(
        classify(&interfaces, Stack::V4, 47_910),
        [endpoint(EndpointKind::Lan, "192.168.1.20")]
    );
}

#[test]
fn addresses_repeated_across_interfaces_are_published_once_and_capped() {
    let mut interfaces: Vec<Interface> = (1..=40)
        .map(|host| interface("eth0", &format!("192.168.1.{host}")))
        .collect();
    interfaces.push(interface("eth1", "192.168.1.1"));
    interfaces.push(interface("Tailscale", "100.64.0.9"));

    let published = classify(&interfaces, Stack::Dual, 47_910);

    assert_eq!(published.len(), MAX_ENDPOINTS);
    assert_eq!(published[0], endpoint(EndpointKind::Lan, "192.168.1.1"));
    assert_eq!(published[1], endpoint(EndpointKind::Lan, "192.168.1.2"));
    assert!(
        published
            .iter()
            .all(|endpoint| endpoint.kind == EndpointKind::Lan)
    );
}
