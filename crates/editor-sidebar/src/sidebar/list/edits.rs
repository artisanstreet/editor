use aqua_ui::collection_runtime::Change;

#[derive(Debug, Default)]
pub(crate) struct Edits {
    changes: Vec<Change>,
}

impl Edits {
    pub(crate) fn replace(&mut self, start: usize, gone: usize, new: usize) {
        if gone == 0 && new == 0 {
            return;
        }
        if let Some(Change::Splice {
            at,
            removed,
            inserted,
        }) = self.changes.last_mut()
            && *at + *inserted == start
        {
            *removed += gone;
            *inserted += new;
        } else {
            self.changes.push(Change::Splice {
                at: start,
                removed: gone,
                inserted: new,
            });
        }
    }

    pub(crate) fn revise(&mut self, index: usize) {
        if let Some(Change::Update { rows }) = self.changes.last_mut()
            && rows.end == index
        {
            rows.end += 1;
        } else {
            self.changes.push(Change::Update {
                rows: index..index + 1,
            });
        }
    }

    pub(crate) fn into_changes(self) -> Vec<Change> {
        self.changes
    }
}
