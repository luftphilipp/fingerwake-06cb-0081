//! The enrolled fingerprints, and the touches that may become one.
//!
//! fprintd cannot store our data. It only stores a short name ("id") for each finger, and we keep
//! the points of its pictures: `<folder>/fp0081-<16 hex digits>/00.points` and so on. The pictures
//! themselves are never saved. The Python version and this one before 1.3.0 did save them
//! (`00.raw`); those are read, and replaced by points once the sensor works.
//!
//! We are never told whether fprintd is enrolling or checking a finger. So an unknown touch gets
//! a new id and becomes a *candidate*. Candidates stay in memory only. When an enrollment is
//! finished, its id appears in fprintd's files, and only then are its points saved. A candidate
//! can never open a login, because fprintd does not know its id.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use getrandom::SysRng;
use p256::elliptic_curve::rand_core::{Rng, UnwrapErr};

use crate::error::{Error, Result};
use crate::image::{Image, HEIGHT, WIDTH};
use crate::matcher::{Features, NEEDED_HITS, THRESHOLD};

const PREFIX: &str = "fp0081-";
const ID_DIGITS: usize = 16;
/// A candidate without a new touch for this long is forgotten.
const CANDIDATE_LIFE: Duration = Duration::from_secs(180);
const CANDIDATE_PICTURES: usize = 8;
/// fprintd's files are at `<user>/<driver>/<device>/<finger>`.
const FPRINTD_DEPTH: usize = 6;

/// A copy with pictures, made by `try-service.sh` before 1.3.0. It is next to our folder.
const OLD_COPY: &str = "templates-before-rust";

struct Candidate {
    /// The points of each picture.
    pictures: Vec<Features>,
    first_touch: Instant,
    last_touch: Instant,
}

/// How often each enrolled finger fitted during one touch.
#[derive(Default)]
pub struct Hits(BTreeMap<String, u32>);

pub struct Templates {
    folder: PathBuf,
    /// Where fprintd keeps its own files. We only read there.
    fprintd_folder: PathBuf,
    enrolled: BTreeMap<String, Vec<Features>>,
    candidates: BTreeMap<String, Candidate>,
}

impl Templates {
    pub fn open(folder: &Path, fprintd_folder: &Path) -> Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(failed("creating the template folder"))?;
        let mut templates = Templates {
            folder: folder.to_owned(),
            fprintd_folder: fprintd_folder.to_owned(),
            enrolled: BTreeMap::new(),
            candidates: BTreeMap::new(),
        };
        templates.refresh()?;
        Ok(templates)
    }

    /// Number of enrolled fingers.
    pub fn enrolled(&self) -> usize {
        self.enrolled.len()
    }

    /// Compares with fprintd's files: saves finished enrollments, deletes the pictures of deleted
    /// fingerprints, forgets old candidates.
    pub fn refresh(&mut self) -> Result<()> {
        // If this fails we stop here: "cannot read" must never look like "all were deleted".
        let mut known = BTreeSet::new();
        find_ids(&self.fprintd_folder, FPRINTD_DEPTH, &mut known)?;

        for id in &known {
            if let Some(candidate) = self.candidates.remove(id) {
                if let Err(e) = self.save(id, &candidate.pictures) {
                    // Keep it, so that the next refresh tries again.
                    self.candidates.insert(id.clone(), candidate);
                    return Err(e);
                }
                self.enrolled.insert(id.clone(), candidate.pictures);
            }
        }

        let entries = fs::read_dir(&self.folder).map_err(failed("reading the template folder"))?;
        for entry in entries {
            let entry = entry.map_err(failed("reading the template folder"))?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| n.starts_with(PREFIX)) else {
                continue; // not ours
            };
            if !known.contains(name) {
                fs::remove_dir_all(entry.path()).map_err(failed("deleting a template"))?;
            } else if !self.enrolled.contains_key(name) {
                self.enrolled.insert(name.to_owned(), load(&entry.path())?);
            }
        }
        self.enrolled.retain(|id, _| known.contains(id));
        self.candidates
            .retain(|_, c| c.last_touch.elapsed() < CANDIDATE_LIFE);
        Ok(())
    }

    /// Compares one picture of a touch. Returns the enrolled finger that fits, if any, and the best
    /// score, also if it was too low. `hits` collects the good comparisons of the whole touch, so
    /// start each touch with an empty one.
    pub fn find(&self, picture: &Features, hits: &mut Hits) -> Result<(Option<&str>, u32)> {
        let (mut found, mut found_score, mut best) = (None, 0, 0);
        for (id, enrolled) in &self.enrolled {
            let mut highest = 0;
            for other in enrolled {
                let score = picture.score(other)?;
                highest = highest.max(score);
                if score >= THRESHOLD {
                    *hits.0.entry(id.clone()).or_default() += 1;
                }
            }
            best = best.max(highest);
            let enough = hits.0.get(id).is_some_and(|&n| n >= NEEDED_HITS);
            if enough && highest >= THRESHOLD && highest > found_score {
                (found, found_score) = (Some(id.as_str()), highest);
            }
        }
        Ok((found, best))
    }

    /// Remembers a touch that fits no enrolled finger, and returns its id: the same id as before
    /// if it is the same finger again, as fprintd needs during enrollment. If it fits several
    /// candidates, the oldest one counts: fprintd compares everything with the first touch.
    pub fn remember(&mut self, mut touch: Vec<Features>) -> Result<String> {
        self.candidates
            .retain(|_, c| c.last_touch.elapsed() < CANDIDATE_LIFE);
        let mut scores = Vec::new();
        for (id, candidate) in &self.candidates {
            let mut best = 0;
            for picture in &touch {
                best = best.max(picture.best_score(&candidate.pictures)?);
            }
            scores.push((candidate.first_touch, id.clone(), best));
        }
        scores.sort();
        let shown: Vec<u32> = scores.iter().map(|s| s.2).collect();
        eprintln!("scores against earlier touches, oldest first: {shown:?}, needed {THRESHOLD}");
        let fits = scores.into_iter().find(|s| s.2 >= THRESHOLD);
        let id = fits.map_or_else(new_id, |s| s.1);
        let candidate = self.candidates.entry(id.clone()).or_insert(Candidate {
            pictures: Vec::new(),
            first_touch: Instant::now(),
            last_touch: Instant::now(),
        });
        candidate.last_touch = Instant::now();
        if candidate.pictures.len() < CANDIDATE_PICTURES {
            // Later pictures are better, because the finger has settled.
            candidate.pictures.extend(touch.pop());
        }
        Ok(id)
    }

    /// Replaces the pictures that older versions saved by their points. Call it only when this
    /// program works: the Python version cannot read points.
    pub fn replace_pictures(&self) -> Result<()> {
        let what = "replacing old pictures";
        for id in self.enrolled.keys() {
            for picture in files(&self.folder.join(id), "raw")? {
                let Some(features) = load_picture(&picture)? else {
                    continue; // damaged, and not used
                };
                let (points, new) = (
                    picture.with_extension("points"),
                    picture.with_extension("new"),
                );
                let bytes = features.to_bytes()?;
                let replace = || -> std::io::Result<()> {
                    match fs::remove_file(&new) {
                        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
                        _ => {}
                    }
                    write_private(&new, &bytes)?;
                    fs::rename(&new, &points)?;
                    fs::File::open(self.folder.join(id))?.sync_all()?;
                    fs::remove_file(&picture)
                };
                replace().map_err(failed(what))?;
            }
        }
        match fs::remove_dir_all(self.folder.with_file_name(OLD_COPY)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(failed(what)(e)),
            _ => Ok(()),
        }
    }

    /// Writes to a temporary folder first and then renames it, so that a crash or power cut never
    /// leaves half a fingerprint behind.
    fn save(&self, id: &str, pictures: &[Features]) -> Result<()> {
        let temporary = self.folder.join("new");
        match fs::remove_dir_all(&temporary) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                return Err(failed("saving a template")(e));
            }
            _ => {}
        }
        let files: Vec<_> = pictures
            .iter()
            .map(Features::to_bytes)
            .collect::<Result<_>>()?;
        let write = || -> std::io::Result<()> {
            DirBuilder::new().mode(0o700).create(&temporary)?;
            for (n, bytes) in files.iter().enumerate() {
                write_private(&temporary.join(format!("{n:02}.points")), bytes)?;
            }
            fs::rename(&temporary, self.folder.join(id))?;
            fs::File::open(&self.folder)?.sync_all()
        };
        write().map_err(failed("saving a template"))
    }
}

fn failed(what: &'static str) -> impl Fn(std::io::Error) -> Error {
    move |e| Error::File(what, e.kind())
}

fn new_id() -> String {
    format!("{PREFIX}{:016x}", UnwrapErr(SysRng).next_u64())
}

/// Writes a new file that only root can read.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

const READING: &str = "reading a template";

/// The files with this ending, sorted.
fn files(folder: &Path, ending: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).map_err(failed(READING))? {
        let path = entry.map_err(failed(READING))?.path();
        if path.extension().is_some_and(|e| e == ending) {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Reads one enrolled finger. Damaged files are skipped, so that the others still work.
fn load(folder: &Path) -> Result<Vec<Features>> {
    let mut features = Vec::new();
    for file in files(folder, "points")? {
        let bytes = fs::read(file).map_err(failed(READING))?;
        features.extend(Features::from_bytes(&bytes));
    }
    for picture in files(folder, "raw")? {
        // After a crash in `replace_pictures` both may exist; that is the same picture.
        if !picture.with_extension("points").exists() {
            features.extend(load_picture(&picture)?);
        }
    }
    Ok(features)
}

/// A picture of an older version. `None` if it is damaged.
fn load_picture(file: &Path) -> Result<Option<Features>> {
    let pixels = fs::read(file).map_err(failed(READING))?;
    if pixels.len() != WIDTH * HEIGHT {
        return Ok(None);
    }
    Features::of(&Image::new(pixels)?).map(Some)
}

/// Collects every id that appears in fprintd's files.
fn find_ids(folder: &Path, depth: usize, ids: &mut BTreeSet<String>) -> Result<()> {
    let reading = "reading fprintd's folder";
    for entry in fs::read_dir(folder).map_err(failed(reading))? {
        let entry = entry.map_err(failed(reading))?;
        let kind = entry.file_type().map_err(failed(reading))?; // does not follow links
        if kind.is_dir() && depth > 0 {
            find_ids(&entry.path(), depth - 1, ids)?;
        } else if kind.is_file() {
            let content = fs::read(entry.path()).map_err(failed(reading))?;
            for part in content.windows(PREFIX.len() + ID_DIGITS) {
                let digits = part.strip_prefix(PREFIX.as_bytes());
                if digits.is_some_and(|d| d.iter().all(u8::is_ascii_hexdigit)) {
                    ids.insert(String::from_utf8_lossy(part).into_owned());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::synthetic::picture;

    /// Two empty folders that are deleted at the end of the test.
    pub struct Folders(pub PathBuf);

    impl Folders {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "fp0081d-test-{:016x}",
                UnwrapErr(SysRng).next_u64()
            ));
            fs::create_dir_all(path.join("fprint/user/virtual_device/0")).unwrap();
            Folders(path)
        }
        fn ours(&self) -> PathBuf {
            self.0.join("templates")
        }
        pub fn open(&self) -> Templates {
            Templates::open(&self.ours(), &self.0.join("fprint")).unwrap()
        }
        fn fprintd_file(&self) -> PathBuf {
            self.0.join("fprint/user/virtual_device/0/7")
        }
        /// What fprintd does at the end of an enrollment.
        pub fn fprintd_saves(&self, id: &str) {
            fs::write(self.fprintd_file(), format!("FP3\0binary\u{1}{id}\0more")).unwrap();
        }
        pub fn saved(&self) -> Vec<String> {
            let mut all: Vec<_> = fs::read_dir(self.ours())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            all.sort();
            all
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn touch(finger: u32, shift: f64) -> (Image, Features) {
        let image = picture(finger, (shift, -shift), 0.0);
        let features = Features::of(&image).unwrap();
        (image, features)
    }

    fn remember(t: &mut Templates, finger: u32, shift: f64) -> String {
        t.remember(vec![touch(finger, shift).1]).unwrap()
    }

    fn find(t: &Templates, finger: u32, shift: f64) -> Option<String> {
        t.find(&touch(finger, shift).1, &mut Hits::default())
            .unwrap()
            .0
            .map(str::to_owned)
    }

    #[test]
    fn a_finger_can_be_enrolled_found_and_deleted() {
        let folders = Folders::new();
        let mut t = folders.open();
        let id = remember(&mut t, 1, 0.0);
        assert_eq!(remember(&mut t, 1, 3.0), id, "same finger, same id");
        assert_ne!(remember(&mut t, 2, 0.0), id, "other finger, other id");

        // Until fprintd has stored the id, nothing matches and nothing is on disk.
        t.refresh().unwrap();
        assert_eq!(find(&t, 1, 1.0), None);
        assert!(folders.saved().is_empty());

        folders.fprintd_saves(&id);
        t.refresh().unwrap();
        assert_eq!(
            folders.saved(),
            std::slice::from_ref(&id),
            "only the enrolled finger is saved"
        );
        assert_eq!(find(&t, 1, 1.0), Some(id.clone()));
        assert_eq!(find(&t, 2, 1.0), None);

        // Also after a restart of the service.
        let mut t = folders.open();
        assert_eq!(find(&t, 1, 1.0), Some(id));

        fs::remove_file(folders.fprintd_file()).unwrap();
        t.refresh().unwrap();
        assert!(folders.saved().is_empty());
        assert_eq!(find(&t, 1, 1.0), None);
    }

    #[test]
    fn one_good_comparison_is_not_enough() {
        let folders = Folders::new();
        let mut t = folders.open();
        let id = remember(&mut t, 1, 0.0);
        folders.fprintd_saves(&id);
        t.refresh().unwrap();
        // Only one enrolled picture: the second good picture of the same touch confirms it.
        let mut hits = Hits::default();
        let (found, score) = t.find(&touch(1, 1.0).1, &mut hits).unwrap();
        assert_eq!(found, None);
        assert!(score >= THRESHOLD);
        assert_eq!(t.find(&touch(2, 1.0).1, &mut hits).unwrap().0, None);
        assert_eq!(t.find(&touch(1, 2.0).1, &mut hits).unwrap().0, Some(&*id));
        // A new touch starts again.
        assert_eq!(find(&t, 1, 1.0), None);
    }

    #[test]
    fn unreadable_fprintd_folder_deletes_nothing() {
        let folders = Folders::new();
        let mut t = folders.open();
        let id = remember(&mut t, 1, 0.0);
        remember(&mut t, 1, 2.0);
        folders.fprintd_saves(&id);
        t.refresh().unwrap();
        fs::rename(folders.0.join("fprint"), folders.0.join("gone")).unwrap();
        assert!(matches!(t.refresh(), Err(Error::File(..))));
        assert_eq!(folders.saved(), std::slice::from_ref(&id));
        assert_eq!(find(&t, 1, 1.0), Some(id));
    }

    #[test]
    fn only_the_owner_can_read_saved_points() {
        let folders = Folders::new();
        let mut t = folders.open();
        let id = remember(&mut t, 1, 0.0);
        folders.fprintd_saves(&id);
        t.refresh().unwrap();
        let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(folders.ours()), 0o700);
        assert_eq!(mode(folders.ours().join(&id)), 0o700);
        assert_eq!(mode(folders.ours().join(&id).join("00.points")), 0o600);
    }

    #[test]
    fn old_candidates_are_forgotten() {
        let folders = Folders::new();
        let mut t = folders.open();
        let id = remember(&mut t, 1, 0.0);
        t.candidates.get_mut(&id).unwrap().last_touch -= CANDIDATE_LIFE;
        assert_ne!(remember(&mut t, 1, 0.0), id);
        assert_eq!(t.candidates.len(), 1);
    }

    #[test]
    fn a_candidate_keeps_at_most_eight_pictures() {
        let folders = Folders::new();
        let mut t = folders.open();
        let id = remember(&mut t, 1, 0.0);
        for n in 0..10 {
            assert_eq!(remember(&mut t, 1, f64::from(n) * 0.5), id);
        }
        assert_eq!(t.candidates[&id].pictures.len(), CANDIDATE_PICTURES);
    }

    #[test]
    fn damaged_files_and_foreign_files_are_ignored() {
        let folders = Folders::new();
        let mut t = folders.open();
        let id = remember(&mut t, 1, 0.0);
        remember(&mut t, 1, 2.0);
        folders.fprintd_saves(&id);
        t.refresh().unwrap();
        fs::write(folders.ours().join(&id).join("02.raw"), "short").unwrap();
        fs::write(folders.ours().join(&id).join("03.points"), "short").unwrap();
        fs::write(folders.ours().join("notes.txt"), "keep me").unwrap();
        let t = folders.open();
        assert_eq!(find(&t, 1, 1.0), Some(id.clone()));
        assert_eq!(folders.saved(), [id, "notes.txt".to_owned()]);
    }

    #[test]
    fn old_pictures_are_replaced_by_points() {
        let folders = Folders::new();
        let id = format!("{PREFIX}0123456789abcdef");
        let folder = folders.ours().join(&id);
        let copy = folders.0.join(OLD_COPY);
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&copy).unwrap();
        for n in 0..3 {
            let picture = touch(1, f64::from(n)).0;
            fs::write(folder.join(format!("0{n}.raw")), picture.pixels()).unwrap();
        }
        // As after a crash: the first picture was replaced already, the second only half.
        fs::write(
            folder.join("00.points"),
            touch(1, 0.0).1.to_bytes().unwrap(),
        )
        .unwrap();
        fs::write(folder.join("01.new"), "half").unwrap();
        folders.fprintd_saves(&id);

        let t = folders.open();
        assert_eq!(t.enrolled[&id].len(), 3);
        assert_eq!(find(&t, 1, 1.0), Some(id.clone()));
        assert_eq!(files(&folder, "raw").unwrap().len(), 3, "not replaced yet");
        t.replace_pictures().unwrap();
        assert_eq!(files(&folder, "raw").unwrap().len(), 0);
        assert_eq!(files(&folder, "new").unwrap().len(), 0);
        assert!(!copy.exists());
        let t = folders.open();
        assert_eq!(t.enrolled[&id].len(), 3);
        assert_eq!(find(&t, 1, 1.0), Some(id));
        assert_eq!(find(&t, 2, 1.0), None);
        t.replace_pictures().unwrap(); // nothing left to do
    }

    /// Developer check with fingers enrolled by the Python version. FP0081_STATE is a *copy* of
    /// its folders (`templates`, `fprint`) with raw pictures of touches in `probes`. Prints only
    /// scores, to compare with Python.
    #[test]
    #[ignore = "needs private pictures"]
    fn fingers_enrolled_by_python() {
        let state = PathBuf::from(std::env::var("FP0081_STATE").unwrap());
        let t = Templates::open(&state.join("templates"), &state.join("fprint")).unwrap();
        let mut probes: Vec<_> = fs::read_dir(state.join("probes"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        probes.sort();
        let scores = probes.iter().map(|p| {
            let touch = Features::of(&Image::new(fs::read(p).unwrap()).unwrap()).unwrap();
            match t.find(&touch, &mut Hits::default()).unwrap() {
                (Some(_), score) => score,
                (None, _) => 0,
            }
        });
        let scores: Vec<_> = scores.collect();
        println!("CHECK {} {scores:?}", t.enrolled());
        // The same again from the saved points.
        t.replace_pictures().unwrap();
        let again = Templates::open(&state.join("templates"), &state.join("fprint")).unwrap();
        let after = probes.iter().map(|p| {
            let touch = Features::of(&Image::new(fs::read(p).unwrap()).unwrap()).unwrap();
            match again.find(&touch, &mut Hits::default()).unwrap() {
                (Some(_), score) => score,
                (None, _) => 0,
            }
        });
        assert_eq!(after.collect::<Vec<_>>(), scores);
    }
}
