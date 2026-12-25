use std::ops::Range;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Prelude {
    pub(crate) start: usize,
    pub(crate) bytes: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Window<'a> {
    text: &'a str,
    start: usize,
    prelude: Option<Prelude>,
}

impl<'a> Window<'a> {
    pub(crate) const fn whole(text: &'a str) -> Self {
        Self::at(text, 0)
    }

    pub(crate) const fn at(text: &'a str, start: usize) -> Self {
        Self {
            text,
            start,
            prelude: None,
        }
    }

    pub(crate) const fn after_prelude(text: &'a str, start: usize, prelude: Prelude) -> Self {
        Self {
            text,
            start,
            prelude: Some(prelude),
        }
    }

    pub(crate) const fn text(&self) -> &'a str {
        self.text
    }

    pub(crate) const fn start(&self) -> usize {
        self.start
    }

    fn shift(&self) -> usize {
        self.prelude.map_or(0, |prelude| prelude.bytes)
    }

    pub(crate) fn absolute(&self, local: usize) -> usize {
        match self.prelude {
            Some(prelude) if local < prelude.bytes => prelude.start + local,
            Some(prelude) => local - prelude.bytes + self.start,
            None => local + self.start,
        }
    }

    pub(crate) fn absolute_range(&self, local: Range<usize>) -> Range<usize> {
        self.absolute(local.start)..self.absolute(local.end)
    }

    pub(crate) fn from(&self, absolute: usize) -> Option<&'a str> {
        self.text
            .get(absolute.checked_sub(self.start)? + self.shift()..)
    }

    pub(crate) fn before(&self, absolute: usize) -> Option<&'a str> {
        self.text
            .get(self.shift()..absolute.checked_sub(self.start)? + self.shift())
    }

    pub(crate) fn get(&self, absolute: Range<usize>) -> Option<&'a str> {
        self.from(absolute.start)?
            .get(..absolute.end.checked_sub(absolute.start)?)
    }

    pub(crate) fn locate(&self, text: &str) -> Option<Range<usize>> {
        let local = (text.as_ptr() as usize).checked_sub(self.text.as_ptr() as usize)?;
        let range = local..local.checked_add(text.len())?;
        (self.text.get(range.clone()) == Some(text)).then(|| self.absolute_range(range))
    }
}
