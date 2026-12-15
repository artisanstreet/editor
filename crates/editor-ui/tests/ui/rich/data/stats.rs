use super::{Sparkline, Stats};

#[test]
fn a_long_sparkline_preserves_adjacent_extremes_and_its_endpoints_in_a_narrow_tile() {
    let mut readings = vec![0; 64_000];
    readings[7_500] = 500;
    readings[7_501] = -500;
    let mut tiles = vec![serde_json::json!({"label":"Traffic","value":42,"sparkline":readings})];
    tiles.extend(
        (1..80).map(|index| serde_json::json!({"label":format!("Line {index}"),"value":index})),
    );
    let stats: Stats = serde_json::from_value(serde_json::json!({"tiles":tiles})).unwrap();
    assert_eq!(stats.tiles.last().unwrap().label, "Line 79");
    let points = Sparkline::points(&stats.tiles[0].sparkline.0, 96.0);
    assert_eq!(points.first(), Some(&(0.0, 0.5)));
    assert_eq!(points.last(), Some(&(1.0, 0.5)));
    assert!(
        points
            .windows(2)
            .any(|pair| pair[0].1 < 0.001 && pair[1].1 > 0.999)
    );
    assert!(points.len() < 400);
}
