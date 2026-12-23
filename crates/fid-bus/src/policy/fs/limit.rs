//! The administrator's folders as they are written (decision D-131, point 3).
//!
//! What an administrator writes in the machine settings holds until an administrator changes it. If the
//! path were followed through every link, whoever can put a link into it would move the limit: a user who may
//! rename the folder of the limit makes a link of its name to somewhere else. So the path is taken as it is
//! written, and a link in it is followed only if none but an administrator can change it: the link and
//! every folder above it belong to the administrator, and no group and nobody else may write to these folders.
//! `/tmp`, which macOS has as a link to `/private/tmp`, is one of those. With any other link the
//! path stands for nothing.
//!
//! On Windows no link is followed, a junction as little as a symbolic link: the file that the administrator
//! wrote has to name the place itself. An access list of macOS is not looked at, as with the machine settings
//! themselves; one of Linux shows in the rights of the group.

use super::own::{plain, same, settled};
use std::io;
use std::path::{Component, Path, PathBuf};

/// How many links a path may have, as Linux counts them.
const MAX_LINKS: usize = 40;

/// What is at a path. A link is not followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    /// Where it leads, if it is a link.
    pub link: Option<PathBuf>,
    /// Who besides an administrator can change what is there, in words: of a link where it leads, of a folder
    /// what is in it.
    pub others: Option<String>,
    /// The rights of a folder as `chmod` takes them, where the system has such.
    pub rights: Option<String>,
}

/// Why a path stands for no place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoPlace {
    /// It leads through a link that does not count.
    Link(String),
    /// This user cannot see where it leads.
    Unseen(String),
}

/// A folder in the words of a refusal, with its rights.
fn folder(path: &Path, rights: Option<&String>) -> String {
    let rights = rights.map_or_else(String::new, |rights| format!(" (its rights are {rights})"));
    format!("the folder {}{rights}", path.display())
}

/// What the system says about `path`.
pub(super) fn look(path: &Path) -> io::Result<Seen> {
    let meta = std::fs::symlink_metadata(path)?;
    // Of Windows too: symbolic links, junctions and mounted volumes.
    let is_link = meta.file_type().is_symlink();
    let link = if is_link { Some(std::fs::read_link(path)?) } else { None };
    #[cfg(unix)]
    let (others, rights) = {
        use std::os::unix::fs::MetadataExt as _;
        let others = match (meta.uid(), meta.mode()) {
            (0, mode) if !is_link && mode & 0o002 != 0 => Some("everybody".to_owned()),
            // The rights of a link mean nothing.
            (0, mode) if !is_link && mode & 0o020 != 0 => Some(format!("the group with ID {}", meta.gid())),
            (0, _) => None,
            (user, _) => Some(format!("the user with ID {user}")),
        };
        (others, (!is_link).then(|| format!("{:03o}", meta.mode() & 0o7777)))
    };
    #[cfg(not(unix))]
    let (others, rights) = (Some("a user".to_owned()), None);
    Ok(Seen { link, others, rights })
}

/// The place that the administrator's `written` path stands for, or why it stands for none.
pub(super) fn place(written: &Path, look: &dyn Fn(&Path) -> io::Result<Seen>) -> Result<PathBuf, NoPlace> {
    let mut rest = written.to_path_buf();
    let mut at = PathBuf::new();
    // The first folder down to `at` that others can change, and who. Of a Windows path all count as such.
    let mut open = Some((String::new(), String::new()));
    let mut links = 0;
    // From the first name on that is not there nothing can be a link. A user can make it, but then it is
    // seen at the next look.
    let mut is_there = true;
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else { return Ok(at) };
        let after = parts.as_path().to_path_buf();
        match part {
            Component::Prefix(_) => at.push(part.as_os_str()),
            Component::RootDir => {
                at.push(part.as_os_str());
                open = match look(&at) {
                    Ok(Seen { link: None, others, rights }) => others.map(|who| (folder(&at, rights.as_ref()), who)),
                    _ => Some((folder(&at, None), "somebody".to_owned())),
                };
            }
            Component::CurDir => {}
            Component::ParentDir => {
                at.pop();
            }
            Component::Normal(name) => {
                let next = at.join(name);
                match if is_there { look(&next) } else { Err(io::ErrorKind::NotFound.into()) } {
                    Ok(Seen { link: Some(target), others, .. }) => {
                        let link = format!("{} is a link", next.display());
                        match (others, open.as_ref()) {
                            _ if cfg!(windows) => return Err(NoPlace::Link(link)),
                            (Some(who), _) => {
                                return Err(NoPlace::Link(format!(
                                    "{link} that belongs to {who}, so it can lead somewhere else tomorrow"
                                )))
                            }
                            (None, Some((folder, who))) => {
                                return Err(NoPlace::Link(format!(
                                    "{link} that {who} can replace, because they can change {folder}"
                                )))
                            }
                            (None, None) => {}
                        }
                        links += 1;
                        if links > MAX_LINKS {
                            return Err(NoPlace::Link(format!("{} leads through too many links", written.display())));
                        }
                        rest = target.join(after);
                        continue;
                    }
                    Ok(Seen { link: None, others, rights }) => {
                        open = open.or_else(|| others.map(|who| (folder(&next, rights.as_ref()), who)));
                    }
                    Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                        is_there = false;
                    }
                    Err(e) => return Err(NoPlace::Unseen(format!("{} cannot be looked at: {e}", next.display()))),
                }
                at = next;
            }
        }
        rest = after;
    }
}

/// [`place`] on this computer, with the letters that the system itself uses for it. A refusal says what to
/// write instead.
pub(super) fn place_here(written: &Path) -> Result<PathBuf, String> {
    settled_here(written).map_err(|no| match (no, settled(written)) {
        (NoPlace::Unseen(why), _) => format!("{why}. A user has to have the right to go through the folders above it"),
        (NoPlace::Link(why), Ok(now)) => {
            format!("{why}. Write the place itself: {}, if that is the one that is meant", now.display())
        }
        (NoPlace::Link(why), Err(_)) => format!("{why}. Write the place itself"),
    })
}

fn settled_here(written: &Path) -> Result<PathBuf, NoPlace> {
    let place = place(written, &look)?;
    let Ok(named) = std::fs::canonicalize(&place).map(plain) else { return Ok(place) };
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    if same(&named, &place) || cfg!(target_os = "macos") && lower(&named) == lower(&place) {
        return Ok(named);
    }
    // A drive that a user has given a letter, a short name of Windows, or a link of this very moment.
    Err(NoPlace::Link(format!("the system calls it {}", named.display())))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const OURS: bool = true;
    const THEIRS: bool = false;

    /// A computer with these folders (a name and nothing) and links, and nothing else.
    fn computer<'a>(there: &'a [(&'a str, &'a str, bool)]) -> impl Fn(&Path) -> io::Result<Seen> + 'a {
        let there: BTreeMap<PathBuf, Seen> = there
            .iter()
            .map(|(path, link, kept)| {
                let link = (!link.is_empty()).then(|| PathBuf::from(link));
                let others = (!kept).then(|| "somebody else".to_owned());
                let rights = link.is_none().then(|| "775".to_owned());
                (PathBuf::from(path), Seen { link, others, rights })
            })
            .collect();
        move |path| there.get(path).cloned().ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn at(there: &[(&str, &str, bool)], written: &str) -> Result<String, String> {
        let shown = place(Path::new(written), &computer(there)).map(|p| p.to_str().unwrap().to_owned());
        shown.map_err(|no| match no {
            NoPlace::Link(why) => why,
            NoPlace::Unseen(why) => format!("unseen: {why}"),
        })
    }

    #[cfg(unix)]
    #[test]
    fn links_of_the_system_are_followed() {
        let mac = [
            ("/", "", OURS),
            ("/tmp", "private/tmp", OURS),
            ("/var", "private/var", OURS),
            ("/private", "", OURS),
            ("/private/tmp", "", THEIRS),
            ("/private/var", "", OURS),
            ("/private/var/data", "", OURS),
        ];
        assert_eq!(at(&mac, "/tmp/metrology").unwrap(), "/private/tmp/metrology");
        assert_eq!(at(&mac, "/var/data/./a").unwrap(), "/private/var/data/a");
        let linux = [
            ("/", "", OURS),
            ("/home", "var/home", OURS),
            ("/var", "", OURS),
            ("/var/home", "", OURS),
            ("/var/home/ada", "", THEIRS),
            ("/var/home/ada/metrology", "", THEIRS),
            ("/data", "/mnt/../srv/data", OURS),
            ("/mnt", "", OURS),
            ("/srv", "", OURS),
            ("/srv/data", "", OURS),
        ];
        assert_eq!(at(&linux, "/home/ada/metrology").unwrap(), "/var/home/ada/metrology");
        assert_eq!(at(&linux, "/data/parts").unwrap(), "/srv/data/parts");
        // What is not there is as it is written.
        assert_eq!(at(&linux, "/none/of/it").unwrap(), "/none/of/it");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_a_user_can_change_is_none() {
        let changed = |there: &[(&str, &str, bool)], written: &str| at(there, written).unwrap_err();
        // The folder of the limit, and one above it.
        let home = [
            ("/", "", OURS),
            ("/home", "", OURS),
            ("/home/u", "", THEIRS),
            ("/home/u/metrology", "outside", THEIRS),
            ("/home/u/work", "outside", OURS),
        ];
        let why = changed(&home, "/home/u/metrology");
        assert!(why.starts_with("/home/u/metrology is a link that belongs to somebody else"), "{why}");
        assert!(changed(&home, "/home/u/metrology/parts/a").starts_with("/home/u/metrology is a link"));
        // The administrator's own link in a folder where somebody else can put another.
        let why = changed(&home, "/home/u/work");
        assert_eq!(
            why,
            "/home/u/work is a link that somebody else can replace, because they can change the folder /home/u (its rights are 775)"
        );
        // A folder of the administrator's in one of a user's is no better, nor behind a link that is followed.
        let below = [
            ("/", "", OURS),
            ("/data", "/shared", OURS),
            ("/shared", "", THEIRS),
            ("/shared/a", "", OURS),
            ("/shared/a/b", "/elsewhere", OURS),
        ];
        assert!(changed(&below, "/data/a/b").starts_with("/shared/a/b is a link"));
        // Another owner of the link itself.
        let link = [("/", "", OURS), ("/data", "/home/u/outside", THEIRS)];
        assert!(changed(&link, "/data").starts_with("/data is a link"));
        // The root of the disk is somebody else's.
        let root = [("/", "", THEIRS), ("/data", "/other", OURS)];
        assert!(changed(&root, "/data").starts_with("/data is a link"));
    }

    #[cfg(unix)]
    #[test]
    fn links_in_a_circle_and_errors_are_none() {
        let circle = [("/", "", OURS), ("/a", "/b", OURS), ("/b", "/a", OURS)];
        assert!(at(&circle, "/a").unwrap_err().contains("too many links"));
        let denied = |path: &Path| match path.to_str() {
            Some("/") => Ok(Seen { link: None, others: None, rights: None }),
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        };
        let unseen = place(Path::new("/a/b"), &denied).unwrap_err();
        assert!(matches!(&unseen, NoPlace::Unseen(why) if why.starts_with("/a cannot be looked at")), "{unseen:?}");
    }

    #[cfg(windows)]
    #[test]
    fn no_link_is_followed() {
        let there = [(r"C:\", "", THEIRS), (r"C:\data", r"D:\data", THEIRS), (r"C:\metrology", "", THEIRS)];
        assert_eq!(at(&there, r"C:\metrology\parts").unwrap(), r"C:\metrology\parts");
        assert_eq!(at(&there, r"C:\data\parts").unwrap_err(), r"C:\data is a link");
    }

    /// The real look: a link that the system has, if this one has it, and one of this user's.
    #[cfg(unix)]
    #[test]
    fn this_computer() {
        for name in ["/bin", "/tmp", "/etc"] {
            let real = std::fs::canonicalize(name).unwrap();
            let kept = look(Path::new("/")).unwrap().others.is_none();
            if kept || real == Path::new(name) {
                assert_eq!(place_here(Path::new(name)), Ok(real), "{name}");
            }
        }
        let base = std::env::temp_dir().join(format!("fid-bus-limit-{}", std::process::id()));
        std::fs::create_dir_all(base.join("folder")).unwrap();
        // Also where the administrator runs the tests.
        std::fs::set_permissions(&base, std::os::unix::fs::PermissionsExt::from_mode(0o777)).unwrap();
        let base = std::fs::canonicalize(base).unwrap();
        std::os::unix::fs::symlink("folder", base.join("link")).unwrap();
        assert_eq!(place_here(&base.join("folder/new")), Ok(base.join("folder/new")));
        let through = place_here(&base.join("link/new"));
        std::fs::remove_dir_all(&base).unwrap();
        let why = through.unwrap_err();
        assert!(why.contains("/link is a link that "), "{why}");
        assert!(why.contains(&format!("Write the place itself: {}, if", base.join("folder/new").display())), "{why}");
    }
}
