use super::{
    Desktop,
    above::{Cover, on_hyprland, on_sway},
    gnome::{EXTENSION, with_extension},
    hyprland::address,
    menus::{Entry, join_in, name_entries},
    places::{Area, place},
};
use serde_json::{Value, json};

fn desktop(variables: &[(&str, &str)]) -> Desktop {
    Desktop::of(|name| {
        variables
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, value)| (*value).to_owned())
    })
}

#[test]
fn a_desktop_is_told_apart_by_what_its_session_says() {
    let wayland = ("WAYLAND_DISPLAY", "wayland-0");
    assert_eq!(
        desktop(&[wayland, ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]),
        Desktop::Gnome
    );
    assert_eq!(
        desktop(&[wayland, ("XDG_CURRENT_DESKTOP", "KDE")]),
        Desktop::Kde
    );
    assert_eq!(
        desktop(&[wayland, ("HYPRLAND_INSTANCE_SIGNATURE", "a")]),
        Desktop::Hyprland
    );
    assert_eq!(desktop(&[wayland, ("SWAYSOCK", "/s")]), Desktop::Sway);
    assert_eq!(
        desktop(&[("DISPLAY", ":0"), ("XDG_CURRENT_DESKTOP", "GNOME")]),
        Desktop::X11
    );
}

#[test]
fn the_extension_joins_the_ones_the_person_already_uses_once() {
    let alone = format!("['{EXTENSION}']");
    assert_eq!(with_extension("@as []"), Some(alone.clone()));
    assert_eq!(with_extension(&alone), None);
    assert_eq!(
        with_extension("['dash@micxgx.gmail.com']"),
        Some(format!("['dash@micxgx.gmail.com', '{EXTENSION}']"))
    );
}

#[test]
fn an_empty_desktop_has_no_window_in_front() {
    let read = |answer: &str| address(answer.as_bytes()).expect("an answer");
    assert_eq!(read("{}"), None);
    assert_eq!(
        read(r#"{"address":"0x5a9c25ebe710"}"#),
        Some(0x5a9c_25eb_e710)
    );
}

fn placed(frames: &[(i32, i32, i32, i32)]) -> Vec<(f64, f64)> {
    let elements: Vec<Value> = frames
        .iter()
        .map(|(x, y, w, h)| json!({"frame":{"x":x,"y":y,"w":w,"h":h}}))
        .collect();
    let mut data = json!({
        "window_bounds":{"x":0,"y":48,"width":640,"height":752},
        "screenshot_width":1280,
        "elements":elements,
    });
    place(&mut data);
    data["elements"]
        .as_array()
        .expect("elements")
        .iter()
        .map(|element| {
            let number = |name: &str| {
                element["screenshot_frame"][name]
                    .as_f64()
                    .expect("a number")
            };
            (number("x"), number("y"))
        })
        .collect()
}

#[test]
fn toolkits_that_count_from_the_screen_and_from_the_window_land_on_the_same_pixels() {
    let from_the_screen = placed(&[(0, 48, 640, 752), (9, 76, 80, 22)]);
    let from_the_window = placed(&[(6, 0, 38, 19), (9, 28, 80, 22)]);
    assert_eq!(from_the_screen[1], (18.0, 56.0));
    assert_eq!(from_the_window[1], (18.0, 56.0));
}

const FLOATING: Cover = Cover {
    x: 100,
    y: 100,
    width: 300,
    height: 200,
};

#[test]
fn a_floating_window_covers_the_tiled_ones_beneath_it() {
    let hyprland = json!([
        {"address":"0x1","mapped":true,"hidden":false,"at":[0,0],"size":[800,600],"workspace":{"id":1},"floating":false},
        {"address":"0x2","mapped":true,"hidden":false,"at":[100,100],"size":[300,200],"workspace":{"id":1},"floating":true},
        {"address":"0x3","mapped":true,"hidden":false,"at":[0,0],"size":[90,90],"workspace":{"id":2},"floating":true},
    ])
    .to_string();
    let above = |window| on_hyprland(hyprland.as_bytes(), window).expect("clients");
    assert_eq!(above(1), [FLOATING]);
    assert_eq!(above(2), []);

    let rect = json!({"x":0,"y":0,"width":800,"height":600});
    let sway = json!({"id":1,"rect":rect,"nodes":[{
        "id":2,"rect":rect,
        "nodes":[{"id":3,"pid":7,"rect":rect,"visible":true}],
        "floating_nodes":[{"id":4,"pid":8,"rect":{"x":100,"y":100,"width":300,"height":200},"visible":true}],
    }]})
    .to_string();
    let above = |window| on_sway(sway.as_bytes(), window).expect("a tree");
    assert_eq!(above(3), [FLOATING]);
    assert_eq!(above(4), []);
}

#[test]
fn a_menu_in_its_own_window_is_read_as_part_of_the_window_it_belongs_to() {
    let at = |x, y, width, height| Area {
        x,
        y,
        width,
        height,
    };
    let mut data = json!({"elements":[
        {"role":"frame","label":"Notes","frame":{"x":100,"y":50,"w":400,"h":300}},
        {"role":"menu item","label":"Copy","frame":{"x":0,"y":0,"w":1,"h":1}},
    ]});
    let entry = |name: &str, area| Entry {
        name: name.to_owned(),
        area,
        enabled: true,
    };
    let entries = [
        entry("Copy", at(0.0, 0.0, 80.0, 40.0)),
        entry("Paste", at(220.0, 140.0, 80.0, 40.0)),
    ];
    join_in(&mut data, at(200.0, 100.0, 800.0, 600.0), &entries);
    assert_eq!(
        data["observations"],
        json!([{
            "role":"menu item","label":"Paste","enabled":true,
            "frame":{"x":110.0,"y":70.0,"w":40.0,"h":20.0},
        }])
    );
}

#[test]
fn entries_get_their_names_only_when_every_one_is_accounted_for() {
    let menu = || json!({"elements":[{"role":"menu item"},{"role":"button"},{"role":"menu item"}]});
    let names = |labels: &[&str]| {
        let mut data = menu();
        name_entries(&mut data, labels.iter().map(ToString::to_string).collect());
        [
            data["elements"][0]["label"].clone(),
            data["elements"][2]["label"].clone(),
        ]
    };
    assert_eq!(names(&["Cut", "Paste"]), [json!("Cut"), json!("Paste")]);
    assert_eq!(names(&["Cut"]), [Value::Null, Value::Null]);
}

fn page_places(window: &Value, elements: &Value) -> (f64, f64) {
    let mut data = json!({
        "window_bounds": window,
        "screenshot_width": window["width"],
        "elements": elements,
    });
    place(&mut data);
    let button = &data["elements"]
        .as_array()
        .expect("elements")
        .iter()
        .find(|element| element["label"] == "Increment")
        .expect("the button")["screenshot_frame"];
    (
        button["x"].as_f64().expect("a number"),
        button["y"].as_f64().expect("a number"),
    )
}

#[test]
fn a_page_in_a_window_that_draws_its_own_shadow_is_not_moved_by_that_shadow_twice() {
    let frame = |x, y, w, h| json!({"x":x,"y":y,"w":w,"h":h});
    let on_x11 = json!([
        {"element_index":0,"role":"frame","frame":frame(200,160,640,620)},
        {"element_index":1,"parent_index":0,"role":"panel","frame":frame(222,179,596,576)},
        {"element_index":2,"parent_index":1,"role":"document web","frame":frame(222,379,596,376)},
        {"element_index":3,"parent_index":2,"role":"button","label":"Increment","in_web_content":true,"frame":frame(254,409,76,21)},
    ]);
    assert_eq!(
        page_places(&json!({"x":200,"y":160,"width":640,"height":620}), &on_x11),
        (32.0, 230.0)
    );
    let on_kde = json!([
        {"element_index":0,"role":"frame","frame":frame(336,88,640,620)},
        {"element_index":1,"parent_index":0,"role":"panel","frame":frame(16,10,608,578)},
        {"element_index":2,"parent_index":1,"role":"document web","frame":frame(16,210,608,378)},
        {"element_index":3,"parent_index":2,"role":"button","label":"Increment","in_web_content":true,"frame":frame(362,309,76,21)},
    ]);
    assert_eq!(
        page_places(&json!({"x":336,"y":88,"width":608,"height":578}), &on_kde),
        (10.0, 211.0)
    );
    let without_a_shadow = json!([
        {"element_index":0,"role":"frame","frame":frame(200,160,620,460)},
        {"element_index":1,"parent_index":0,"role":"panel","frame":frame(200,187,620,433)},
        {"element_index":2,"parent_index":1,"role":"document web","frame":frame(200,187,620,433)},
        {"element_index":3,"parent_index":2,"role":"button","label":"Increment","in_web_content":true,"frame":frame(210,198,76,21)},
    ]);
    assert_eq!(
        page_places(
            &json!({"x":200,"y":160,"width":620,"height":460}),
            &without_a_shadow
        ),
        (10.0, 38.0)
    );
}
