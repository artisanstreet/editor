use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::config::LayoutConfig;
use crate::ir::Graph;
use crate::theme::Theme;

use super::text::measure_label;
use super::{
    DiagramData, EdgeLayout, Layout, NodeLayout, SankeyLayout, SankeyLinkLayout, SankeyNodeLayout,
    resolve_node_style,
};

impl SankeyLayout {
    pub(crate) const LABEL_FONT_SIZE: f32 = 14.0;
}

pub(super) fn compute_sankey_layout(graph: &Graph, theme: &Theme, config: &LayoutConfig) -> Layout {
    const SANKEY_MIN_WIDTH: f32 = 560.0;
    const SANKEY_MAX_WIDTH: f32 = 640.0;
    const SANKEY_HEIGHT: f32 = 360.0;
    const SANKEY_NODE_WIDTH: f32 = 10.0;
    const SANKEY_PALETTE: [&str; 10] = [
        "#4e79a7", "#f28e2c", "#e15759", "#76b7b2", "#59a14f", "#edc949", "#af7aa1", "#ff9da7",
        "#9c755f", "#bab0ab",
    ];

    let mut node_ids: Vec<String> = graph.nodes.keys().cloned().collect();
    node_ids.sort_by(|a, b| {
        let order_a = graph.node_order.get(a).copied().unwrap_or(usize::MAX);
        let order_b = graph.node_order.get(b).copied().unwrap_or(usize::MAX);
        order_a.cmp(&order_b).then_with(|| a.cmp(b))
    });

    let node_count = node_ids.len();
    let mut id_to_idx: HashMap<String, usize> = HashMap::new();
    for (idx, id) in node_ids.iter().enumerate() {
        id_to_idx.insert(id.clone(), idx);
    }

    #[derive(Debug, Clone)]
    struct SankeyEdgeData {
        from_idx: usize,
        to_idx: usize,
        value: f32,
    }

    let mut edges_data: Vec<SankeyEdgeData> = Vec::new();
    let mut incoming: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    let mut indegree: Vec<usize> = vec![0; node_count];
    let mut in_total: Vec<f32> = vec![0.0; node_count];
    let mut out_total: Vec<f32> = vec![0.0; node_count];

    for edge in &graph.edges {
        let Some(&from_idx) = id_to_idx.get(&edge.from) else {
            continue;
        };
        let Some(&to_idx) = id_to_idx.get(&edge.to) else {
            continue;
        };
        let raw_value = edge
            .label
            .as_deref()
            .and_then(|text| text.parse::<f32>().ok())
            .unwrap_or(1.0);
        let value = if raw_value.is_finite() {
            raw_value.max(0.0)
        } else {
            0.0
        };
        let edge_idx = edges_data.len();
        edges_data.push(SankeyEdgeData {
            from_idx,
            to_idx,
            value,
        });
        outgoing[from_idx].push(edge_idx);
        incoming[to_idx].push(edge_idx);
        indegree[to_idx] += 1;
        out_total[from_idx] += value;
        in_total[to_idx] += value;
    }

    let mut ranks = vec![0usize; node_count];
    let mut indegree_work = indegree;
    let mut queue: VecDeque<usize> = indegree_work
        .iter()
        .enumerate()
        .filter_map(|(idx, deg)| (*deg == 0).then_some(idx))
        .collect();
    let mut topo = Vec::with_capacity(node_count);
    while let Some(node_idx) = queue.pop_front() {
        topo.push(node_idx);
        for &edge_idx in &outgoing[node_idx] {
            let to_idx = edges_data[edge_idx].to_idx;
            if indegree_work[to_idx] > 0 {
                indegree_work[to_idx] -= 1;
                if indegree_work[to_idx] == 0 {
                    queue.push_back(to_idx);
                }
            }
        }
    }
    if topo.len() == node_count {
        for &node_idx in &topo {
            for &edge_idx in &outgoing[node_idx] {
                let to_idx = edges_data[edge_idx].to_idx;
                ranks[to_idx] = ranks[to_idx].max(ranks[node_idx] + 1);
            }
        }
    }

    let max_rank = ranks.iter().copied().max().unwrap_or(0);
    let num_ranks = max_rank + 1;
    let sankey_width = (SANKEY_MIN_WIDTH + num_ranks.saturating_sub(2) as f32 * 25.0)
        .clamp(SANKEY_MIN_WIDTH, SANKEY_MAX_WIDTH);
    let gap_x = if num_ranks > 1 {
        ((sankey_width - SANKEY_NODE_WIDTH * num_ranks as f32) / (num_ranks - 1) as f32).max(0.0)
    } else {
        0.0
    };

    let mut totals = vec![0.0f32; node_count];
    for idx in 0..node_count {
        let total = in_total[idx].max(out_total[idx]);
        totals[idx] = if total > 0.0 { total } else { 1.0 };
    }
    let mut columns = vec![Vec::new(); num_ranks];
    for (idx, rank) in ranks.iter().copied().enumerate() {
        columns[rank].push(idx);
    }

    let gap_y = |count: usize| 12.0_f32.min(SANKEY_HEIGHT / (2 * count.max(1)) as f32);
    let space = |count: usize| SANKEY_HEIGHT - gap_y(count) * count.saturating_sub(1) as f32;
    let scale = columns
        .iter()
        .filter(|column| !column.is_empty())
        .map(|column| {
            let total: f32 = column.iter().map(|&idx| totals[idx]).sum();
            space(column.len()) / total
        })
        .reduce(f32::min)
        .unwrap_or(1.0);

    let node_x: Vec<_> = ranks
        .iter()
        .map(|&rank| rank as f32 * (SANKEY_NODE_WIDTH + gap_x))
        .collect();
    let node_h: Vec<_> = totals.iter().map(|total| total * scale).collect();
    let row_height = |idx: usize| node_h[idx].max(SankeyLayout::LABEL_FONT_SIZE * 2.7);
    let column_height = |column: &[usize]| {
        column.iter().copied().map(row_height).sum::<f32>()
            + gap_y(column.len()) * column.len().saturating_sub(1) as f32
    };
    let chart_height = columns
        .iter()
        .map(|column| column_height(column))
        .fold(SANKEY_HEIGHT, f32::max);
    let mut node_y = vec![0.0f32; node_count];
    for column in &columns {
        let mut top = (chart_height - column_height(column)) / 2.0;
        for &idx in column {
            let row = row_height(idx);
            node_y[idx] = top + (row - node_h[idx]) / 2.0;
            top += row + gap_y(column.len());
        }
    }

    let endpoint_centers = |buckets: &mut [Vec<usize>], opposite: fn(&SankeyEdgeData) -> usize| {
        let mut centers = vec![0.0; edges_data.len()];
        for (idx, links) in buckets.iter_mut().enumerate() {
            links.sort_by(|&a, &b| {
                node_y[opposite(&edges_data[a])].total_cmp(&node_y[opposite(&edges_data[b])])
            });
            let mut top = node_y[idx];
            for &edge in links.iter() {
                let thickness = edges_data[edge].value * scale;
                centers[edge] = top + thickness / 2.0;
                top += thickness;
            }
        }
        centers
    };
    let starts = endpoint_centers(&mut outgoing, |edge| edge.to_idx);
    let ends = endpoint_centers(&mut incoming, |edge| edge.from_idx);

    let mut node_colors = Vec::with_capacity(node_count);
    for idx in 0..node_count {
        let default_color = SANKEY_PALETTE[idx % SANKEY_PALETTE.len()].to_string();
        let mut style = resolve_node_style(node_ids[idx].as_str(), graph);
        let color = style.fill.clone().unwrap_or(default_color);
        if style.fill.is_none() {
            style.fill = Some(color.clone());
        }
        if style.stroke.is_none() {
            style.stroke = Some("none".to_string());
        }
        if style.stroke_width.is_none() {
            style.stroke_width = Some(0.0);
        }
        node_colors.push((color, style));
    }

    let mut nodes = BTreeMap::new();
    let mut sankey_nodes = Vec::with_capacity(node_count);
    for idx in 0..node_count {
        let id = node_ids[idx].clone();
        let label = graph
            .nodes
            .get(&id)
            .map(|node| node.label.clone())
            .unwrap_or_else(|| id.clone());
        let (color, style) = &node_colors[idx];
        let label_block = measure_label(&label, theme, config);
        nodes.insert(
            id.clone(),
            NodeLayout {
                id: id.clone(),
                x: node_x[idx],
                y: node_y[idx],
                width: SANKEY_NODE_WIDTH,
                height: node_h[idx],
                label: label_block,
                shape: crate::ir::NodeShape::Rectangle,
                style: style.clone(),
                link: graph.node_links.get(&id).cloned(),
                anchor_subgraph: None,
                hidden: false,
                icon: None,
            },
        );
        sankey_nodes.push(SankeyNodeLayout {
            id: id.clone(),
            label,
            total: totals[idx],
            rank: ranks[idx],
            x: node_x[idx],
            y: node_y[idx],
            width: SANKEY_NODE_WIDTH,
            height: node_h[idx],
            color: color.clone(),
        });
    }

    let mut edges = Vec::with_capacity(edges_data.len());
    let mut sankey_links = Vec::with_capacity(edges_data.len());
    for (edge_idx, edge) in edges_data.iter().enumerate() {
        let from_id = node_ids[edge.from_idx].clone();
        let to_id = node_ids[edge.to_idx].clone();
        let thickness = edge.value * scale;
        if thickness <= 0.0 {
            continue;
        }
        let start_x = node_x[edge.from_idx] + SANKEY_NODE_WIDTH;
        let end_x = node_x[edge.to_idx];
        let start_y = starts[edge_idx];
        let end_y = ends[edge_idx];
        let (color_start, _) = &node_colors[edge.from_idx];
        let (color_end, _) = &node_colors[edge.to_idx];
        let gradient_id = format!("sankey-grad-{edge_idx}");

        edges.push(EdgeLayout {
            from: from_id.clone(),
            to: to_id.clone(),
            label: None,
            start_label: None,
            end_label: None,
            label_anchor: None,
            start_label_anchor: None,
            end_label_anchor: None,
            points: vec![(start_x, start_y), (end_x, end_y)],
            directed: false,
            arrow_start: false,
            arrow_end: false,
            arrow_start_kind: None,
            arrow_end_kind: None,
            start_decoration: None,
            end_decoration: None,
            style: crate::ir::EdgeStyle::Solid,
            override_style: crate::ir::EdgeStyleOverride {
                stroke: Some(color_start.clone()),
                stroke_width: Some(thickness),
                dasharray: None,
                label_color: None,
            },
        });
        sankey_links.push(SankeyLinkLayout {
            source: from_id,
            target: to_id,
            value: edge.value,
            thickness,
            start: (start_x, start_y),
            end: (end_x, end_y),
            color_start: color_start.clone(),
            color_end: color_end.clone(),
            gradient_id,
        });
    }

    Layout {
        kind: graph.kind,
        nodes,
        edges,
        subgraphs: Vec::new(),
        width: sankey_width,
        height: chart_height,
        diagram: DiagramData::Sankey(SankeyLayout {
            width: sankey_width,
            height: chart_height,
            node_width: SANKEY_NODE_WIDTH,
            nodes: sankey_nodes,
            links: sankey_links,
        }),
    }
}
