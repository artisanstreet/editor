use std::sync::Arc;

const CHUNK: usize = 64;

#[derive(Clone, Debug)]
struct Chunk<T>(Vec<T>);

#[derive(Debug)]
pub struct Spine<T> {
    chunks: Vec<Arc<Chunk<T>>>,
}

impl<T> Clone for Spine<T> {
    fn clone(&self) -> Self {
        Self {
            chunks: self.chunks.clone(),
        }
    }
}

impl<T> Default for Spine<T> {
    fn default() -> Self {
        Self { chunks: Vec::new() }
    }
}

impl<T> Spine<T> {
    #[must_use]
    pub fn len(&self) -> usize {
        self.chunks
            .last()
            .map_or(0, |last| (self.chunks.len() - 1) * CHUNK + last.0.len())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    #[must_use]
    pub fn get(&self, at: usize) -> Option<&T> {
        self.chunks.get(at / CHUNK)?.0.get(at % CHUNK)
    }

    #[must_use]
    pub fn last(&self) -> Option<&T> {
        self.chunks.last()?.0.last()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.chunks.iter().flat_map(|chunk| chunk.0.iter())
    }

    pub(crate) fn partition_point(&self, before: impl Fn(&T) -> bool) -> usize {
        let chunk = self
            .chunks
            .partition_point(|chunk| chunk.0.last().is_some_and(&before));
        self.chunks.get(chunk).map_or(self.len(), |items| {
            chunk * CHUNK + items.0.partition_point(&before)
        })
    }
}

impl<T: Clone> Spine<T> {
    pub fn push(&mut self, item: T) {
        match self.chunks.last_mut().filter(|chunk| chunk.0.len() < CHUNK) {
            Some(chunk) => Arc::make_mut(chunk).0.push(item),
            None => self.chunks.push(Arc::new(Chunk(vec![item]))),
        }
    }

    pub fn truncate(&mut self, len: usize) {
        if len >= self.len() {
            return;
        }
        self.chunks.truncate(len.div_ceil(CHUNK));
        if let Some(chunk) = self.chunks.last_mut()
            && !len.is_multiple_of(CHUNK)
        {
            Arc::make_mut(chunk).0.truncate(len % CHUNK);
        }
    }
}

impl<T: Clone> Extend<T> for Spine<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.push(item);
        }
    }
}

impl<T: Clone> FromIterator<T> for Spine<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut spine = Self::default();
        spine.extend(iter);
        spine
    }
}
