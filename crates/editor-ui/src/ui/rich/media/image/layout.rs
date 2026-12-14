pub(super) struct Row {
    pub(super) widths: Vec<f32>,
    pub(super) height: f32,
}

struct Break {
    end: usize,
    height: f32,
    cost: f32,
}

pub(super) fn rows(aspects: &[f32], width: f32, gap: f32) -> Vec<Row> {
    let target = (width * 0.38).clamp(140.0, 260.0);
    let limit = if aspects.len() == 1 { 480.0 } else { 360.0 };
    let mut breaks = Vec::<Break>::with_capacity(aspects.len());
    for start in (0..aspects.len()).rev() {
        let mut available = width;
        let mut sum = 0.0;
        let mut options = Vec::with_capacity(4);
        for (offset, aspect) in aspects[start..].iter().take(4).enumerate() {
            if available <= 0.0 {
                break;
            }
            sum += aspect;
            let end = start + offset + 1;
            let height = (available / sum).min(limit);
            let space = f32::mul_add(height, -sum, available) / width;
            let rest = if end == aspects.len() {
                0.0
            } else {
                breaks[aspects.len() - end - 1].cost
            };
            let loss = 2.0f32.mul_add(space.powi(2), (height / target).ln().powi(2));
            options.push(Break {
                end,
                height,
                cost: rest + loss + 0.10,
            });
            available -= gap;
        }
        breaks.push(
            options
                .into_iter()
                .min_by(|a, b| a.cost.total_cmp(&b.cost))
                .expect("invariant: a gallery with positive width always fits its first picture"),
        );
    }
    let mut result = Vec::new();
    let mut start = 0;
    while start < aspects.len() {
        let line = &breaks[aspects.len() - start - 1];
        result.push(Row {
            widths: aspects[start..line.end]
                .iter()
                .map(|aspect| aspect * line.height)
                .collect(),
            height: line.height,
        });
        start = line.end;
    }
    result
}
