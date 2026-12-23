const INTERVENTION: &str = "USER_INTERVENTION:";
const HEADER: &str = "user\nThe following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=";
const END: &str = "</SYSTEM_MESSAGE>";

#[derive(Debug, Default)]
pub enum Reply {
    #[default]
    LineStart,
    Prose,
    Candidate(String),
    Notification(usize),
}

impl Reply {
    #[must_use]
    pub fn push(&mut self, chunk: &str) -> String {
        let mut visible = String::new();
        for part in chunk.split_inclusive('\n') {
            if matches!(self, Self::LineStart) {
                *self = Self::Candidate(String::new());
            }
            match self {
                Self::Candidate(buffer) => {
                    buffer.push_str(part);
                    let header = match buffer.strip_prefix(INTERVENTION) {
                        Some(line) => match line.split_once('\n') {
                            Some((_, rest)) => rest,
                            None => continue,
                        },
                        None if INTERVENTION.starts_with(buffer.as_str()) => continue,
                        None => buffer.as_str(),
                    };
                    if header.starts_with(HEADER) {
                        *self = Self::Notification(0);
                        continue;
                    }
                    if HEADER.starts_with(header) {
                        continue;
                    }
                    visible.push_str(buffer);
                }
                Self::Prose => visible.push_str(part),
                Self::Notification(matched) => {
                    for (index, byte) in part.bytes().enumerate() {
                        *matched = if byte == END.as_bytes()[*matched] {
                            *matched + 1
                        } else {
                            usize::from(byte == b'<')
                        };
                        if *matched == END.len() {
                            visible.push_str(part.split_at(index + 1).1);
                            *self = Self::Prose;
                            break;
                        }
                    }
                    if matches!(self, Self::Notification(_)) {
                        continue;
                    }
                }
                Self::LineStart => unreachable!("a new line starts a reply candidate"),
            }
            *self = if part.ends_with('\n') {
                Self::LineStart
            } else {
                Self::Prose
            };
        }
        visible
    }

    #[must_use]
    pub fn finish(&mut self) -> Option<String> {
        match std::mem::take(self) {
            Self::Candidate(text) => Some(text),
            Self::LineStart | Self::Prose | Self::Notification(_) => None,
        }
    }
}

pub fn clean_saved_reply(text: &mut String) {
    if text.contains(HEADER) {
        let mut reply = Reply::default();
        let mut visible = reply.push(text);
        if let Some(tail) = reply.finish() {
            visible.push_str(&tail);
        }
        *text = visible;
    }
}
