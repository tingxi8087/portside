// macOS packs multiple directory entries and their allocation metadata into one syscall.
use std::{
    ffi::OsString,
    fs, io,
    os::unix::{ffi::OsStringExt, fs::MetadataExt, io::AsRawFd},
    path::Path,
};
pub(super) struct Item {
    pub name: OsString,
    pub dir: bool,
    pub bytes: u64,
    pub link: Option<u64>,
    pub dev: u64,
}
fn metadata(path: &Path, name: OsString) -> io::Result<Item> {
    let m = fs::symlink_metadata(path.join(&name))?;
    Ok(Item {
        name,
        dir: m.is_dir(),
        bytes: if m.is_dir() { 0 } else { m.blocks() * 512 },
        link: (!m.is_dir() && m.nlink() > 1).then_some(m.ino()),
        dev: m.dev() as u64,
    })
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(b.get(i..i + 8)?.try_into().ok()?))
}
#[cfg(target_os = "macos")]
fn unpack(dir: &Path, b: &[u8]) -> Option<io::Result<Item>> {
    use libc::*;
    let common = u32_at(b, 4)?;
    let file = u32_at(b, 16)?;
    // Each record starts with its 4-byte length and 20-byte returned-attribute
    // bitmap. Fields follow attr.h order, packed on 4-byte boundaries.
    let reference: usize = 24;
    if common & ATTR_CMN_NAME == 0 {
        return None;
    }
    let start = reference.checked_add(u32_at(b, reference)? as usize)?;
    let len = u32_at(b, reference + 4)? as usize;
    let name = OsString::from_vec(
        b.get(start..start.checked_add(len.checked_sub(1)?)?)?
            .to_vec(),
    );
    let required = ATTR_CMN_DEVID | ATTR_CMN_OBJTYPE | ATTR_CMN_FILEID;
    if common & required != required {
        return Some(metadata(dir, name));
    }
    let dev = u32_at(b, 32)? as u64;
    let kind = u32_at(b, 36)?;
    let inode = u64_at(b, 40)?;
    if kind == 2 {
        return Some(Ok(Item {
            name,
            dir: true,
            bytes: 0,
            link: None,
            dev,
        }));
    }
    if file & (ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE)
        != (ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE)
    {
        return Some(metadata(dir, name));
    }
    Some(Ok(Item {
        name,
        dir: false,
        bytes: u64_at(b, 52)?,
        link: (u32_at(b, 48)? > 1).then_some(inode),
        dev,
    }))
}

pub(super) fn entries(
    path: &Path,
    mut batch: impl FnMut(Vec<Item>, u64) -> bool,
) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use libc::*;
        use std::os::unix::fs::OpenOptionsExt;
        let fd = fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_DIRECTORY | O_NOFOLLOW)
            .open(path)?;
        let mut attrs = attrlist {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: ATTR_CMN_RETURNED_ATTRS
                | ATTR_CMN_NAME
                | ATTR_CMN_DEVID
                | ATTR_CMN_OBJTYPE
                | ATTR_CMN_FILEID,
            volattr: 0,
            dirattr: 0,
            fileattr: ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE,
            forkattr: 0,
        };
        let mut buf = vec![0u8; 32768];
        let mut first = true;
        loop {
            let count = unsafe {
                getattrlistbulk(
                    fd.as_raw_fd(),
                    (&mut attrs as *mut attrlist).cast(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    0,
                )
            };
            if count < 0 {
                let e = io::Error::last_os_error();
                if first && matches!(e.raw_os_error(), Some(ENOTSUP | EINVAL | ENOSYS)) {
                    break;
                }
                return Err(e);
            }
            if count == 0 {
                return Ok(());
            }
            first = false;
            let mut data = buf.as_slice();
            let mut values = Vec::with_capacity(count as usize);
            let mut skipped = 0;
            for _ in 0..count {
                let len = u32_at(data, 0).unwrap_or(0) as usize;
                if len < 24 || len > data.len() {
                    return Err(io::Error::other("无效的目录记录"));
                }
                match unpack(path, &data[..len]) {
                    Some(Ok(item)) => values.push(item),
                    _ => skipped += 1,
                }
                data = &data[len..];
            }
            if !batch(values, skipped) {
                return Ok(());
            }
        }
    }
    let mut items = Vec::new();
    let mut skipped = 0;
    for e in fs::read_dir(path)? {
        match e.and_then(|e| metadata(path, e.file_name())) {
            Ok(item) => items.push(item),
            Err(_) => skipped += 1,
        }
        if items.len() + skipped as usize >= 128 {
            if !batch(std::mem::take(&mut items), skipped) {
                return Ok(());
            }
            skipped = 0;
        }
    }
    batch(items, skipped);
    Ok(())
}
