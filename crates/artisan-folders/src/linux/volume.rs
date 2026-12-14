use crate::{
    Failure, Folder, FolderId, SourceError,
    catalog::{Catalog, LookupError},
};
use fuser::{
    Errno, FileAttr, FileHandle, FileType, Filesystem, Generation, INodeNo, ReplyAttr,
    ReplyDirectory, ReplyEntry, Request,
};
use std::{
    collections::HashMap,
    ffi::OsStr,
    sync::{Arc, Mutex, Weak},
    time::{Duration, UNIX_EPOCH},
};

const TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
struct Node {
    parent: INodeNo,
    modified: i64,
}

pub(super) struct Volume(Weak<Tree>);

pub(super) struct Tree {
    pub(super) catalog: Mutex<Catalog>,
    nodes: Mutex<HashMap<INodeNo, Node>>,
    listings: Mutex<HashMap<INodeNo, Arc<Listing>>>,
}

struct Listing {
    entries: Arc<[Folder]>,
    names: HashMap<String, usize>,
}

fn inode(id: FolderId) -> Result<INodeNo, Errno> {
    id.0.checked_add(1).map(INodeNo).ok_or(Errno::EOVERFLOW)
}

fn status(error: &LookupError) -> Errno {
    match error {
        LookupError::Missing(_)
        | LookupError::Outside { .. }
        | LookupError::Component(_)
        | LookupError::Exchange {
            source: SourceError::Declined(Failure::Gone),
            ..
        } => Errno::ENOENT,
        LookupError::Exchange {
            source: SourceError::Declined(Failure::Denied),
            ..
        } => Errno::EACCES,
        LookupError::Exchange {
            source: SourceError::Declined(Failure::Busy),
            ..
        } => Errno::EAGAIN,
        LookupError::Exchange { .. } | LookupError::Invalid(_) => Errno::EIO,
    }
}

fn attributes(ino: INodeNo, modified: i64) -> FileAttr {
    let seconds = modified.unsigned_abs().min(253_402_300_799);
    let time = if modified < 0 {
        UNIX_EPOCH
    } else {
        UNIX_EPOCH + Duration::from_secs(seconds)
    };
    FileAttr {
        ino,
        kind: FileType::Directory,
        perm: 0o555,
        nlink: 2,
        uid: rustix::process::geteuid().as_raw(),
        gid: rustix::process::getegid().as_raw(),
        atime: time,
        mtime: time,
        ctime: time,
        crtime: time,
        size: 0,
        blocks: 0,
        rdev: 0,
        blksize: 4096,
        flags: 0,
    }
}

impl Tree {
    pub(super) fn share(self: &Arc<Self>) -> Volume {
        Volume(Arc::downgrade(self))
    }

    pub(super) fn new(catalog: Catalog) -> Self {
        Self {
            catalog: Mutex::new(catalog),
            nodes: Mutex::new(HashMap::from([(
                INodeNo::ROOT,
                Node {
                    parent: INodeNo::ROOT,
                    modified: 0,
                },
            )])),
            listings: Mutex::default(),
        }
    }

    fn node(&self, ino: INodeNo) -> Result<Node, Errno> {
        self.nodes
            .lock()
            .expect("invariant: the FUSE inode table is intact")
            .get(&ino)
            .copied()
            .ok_or(Errno::ENOENT)
    }

    fn children(&self, parent: INodeNo) -> Result<Arc<Listing>, Errno> {
        let mut listings = self
            .listings
            .lock()
            .expect("invariant: FUSE listings are intact");
        if let Some(listing) = listings.get(&parent) {
            return Ok(Arc::clone(listing));
        }
        let id = FolderId(parent.0.checked_sub(1).ok_or(Errno::ENOENT)?);
        let children = self
            .catalog
            .lock()
            .expect("invariant: the FUSE catalog is intact")
            .list(id)
            .map_err(|error| {
                tracing::warn!(?id, ?error, "Cannot load Linux project folders");
                status(&error)
            })?;
        let mut nodes = self
            .nodes
            .lock()
            .expect("invariant: the FUSE inode table is intact");
        let mut names = HashMap::with_capacity(children.len());
        for (index, child) in children.iter().enumerate() {
            names.insert(child.name.clone(), index);
            nodes.insert(
                inode(child.id)?,
                Node {
                    parent,
                    modified: child.modified,
                },
            );
        }
        let listing = Arc::new(Listing {
            entries: children,
            names,
        });
        listings.insert(parent, Arc::clone(&listing));
        Ok(listing)
    }

    fn find(&self, parent: INodeNo, name: &OsStr) -> Result<FileAttr, Errno> {
        let name = name.to_str().ok_or(Errno::ENOENT)?;
        if name.starts_with('.') {
            return Err(Errno::ENOENT);
        }
        let children = self.children(parent)?;
        let index = children.names.get(name).ok_or(Errno::ENOENT)?;
        let entry = &children.entries[*index];
        Ok(attributes(inode(entry.id)?, entry.modified))
    }

    fn read(&self, ino: INodeNo, offset: u64, reply: &mut ReplyDirectory) -> Result<(), Errno> {
        let parent = self.node(ino)?.parent;
        let children = self.children(ino)?;
        let entries = [Ok::<_, Errno>((ino, ".")), Ok((parent, ".."))]
            .into_iter()
            .chain(
                children
                    .entries
                    .iter()
                    .map(|child| Ok((inode(child.id)?, child.name.as_str()))),
            );
        for (index, entry) in entries.enumerate().skip(
            usize::try_from(offset)
                .expect("invariant: supported Linux targets have 64-bit offsets"),
        ) {
            let (inode, name) = entry?;
            if reply.add(inode, index as u64 + 1, FileType::Directory, name) {
                break;
            }
        }
        Ok(())
    }
}

impl Volume {
    fn tree(&self) -> Result<Arc<Tree>, Errno> {
        self.0.upgrade().ok_or(Errno::ESTALE)
    }
}

impl Filesystem for Volume {
    fn getattr(&self, _req: &Request, ino: INodeNo, _handle: Option<FileHandle>, reply: ReplyAttr) {
        match self.tree().and_then(|tree| tree.node(ino)) {
            Ok(node) => reply.attr(&TTL, &attributes(ino, node.modified)),
            Err(error) => reply.error(error),
        }
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        match self.tree().and_then(|tree| tree.find(parent, name)) {
            Ok(attr) => reply.entry(&TTL, &attr, Generation(1)),
            Err(error) => reply.error(error),
        }
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        match self
            .tree()
            .and_then(|tree| tree.read(ino, offset, &mut reply))
        {
            Ok(()) => reply.ok(),
            Err(error) => reply.error(error),
        }
    }
}
