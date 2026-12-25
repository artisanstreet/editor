use super::*;

#[test]
fn sway_reports_the_layout_of_the_real_keyboard() {
    let answer = br#"[
        {"identifier":"0:0:wlr_virtual_keyboard_v1","type":"keyboard","xkb_active_layout_index":2},
        {"identifier":"1:1:AT_keyboard","type":"keyboard","xkb_active_layout_index":1},
        {"identifier":"2:7:Mouse","type":"pointer"}
    ]"#;
    assert_eq!(sway_group(answer).unwrap(), Some(1));
}

#[test]
fn hyprland_reports_the_layout_of_the_main_keyboard() {
    let answer = br#"{"mice":[],"keyboards":[
        {"name":"power-button","main":false,"active_layout_index":0},
        {"name":"at-keyboard","main":true,"active_layout_index":1},
        {"name":"hl-virtual-keyboard-probe","main":false,"active_layout_index":2}
    ]}"#;
    assert_eq!(hyprland_group(answer).unwrap(), Some(1));
}
