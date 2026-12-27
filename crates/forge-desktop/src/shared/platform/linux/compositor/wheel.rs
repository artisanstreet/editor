#[derive(Debug, Default)]
pub(crate) struct Steps {
    x: i32,
    y: i32,
}

impl Steps {
    pub(crate) fn push(&mut self, x: i32, y: i32) -> (i32, i32) {
        fn advance(rest: &mut i32, delta: i32) -> i32 {
            let total = rest.saturating_add(delta);
            *rest = total % 120;
            total / 120
        }
        (advance(&mut self.x, x), advance(&mut self.y, y))
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/wheel.rs"]
mod tests;
