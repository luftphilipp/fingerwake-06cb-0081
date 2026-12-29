//! Developer tool: runs the service's own code on touches saved by `record`. Prints only counts.
//!   replay <folder>
use std::collections::BTreeMap;
use std::fs;

use fp0081d::capture::FRAMES;
use fp0081d::image::{Blank, Image, HEIGHT, WIDTH};
use fp0081d::matcher::{Features, NEEDED_HITS, THRESHOLD};

fn main() {
    let folder = std::env::args().nth(1).expect("a folder");
    let blank = Blank::from_bytes(&fs::read(format!("{folder}/blank")).unwrap()).unwrap();
    let mut touches: BTreeMap<String, BTreeMap<String, Vec<Features>>> = BTreeMap::new();
    for entry in fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let Some(name) = name.strip_suffix(".raw") else { continue };
        let bytes = fs::read(&path).unwrap();
        let features = (0..FRAMES).map(|n| {
            let pixels = bytes[n * WIDTH * HEIGHT..][..WIDTH * HEIGHT].to_vec();
            Features::of(&blank.remove(n, &Image::new(pixels).unwrap())).unwrap()
        });
        let (touch, round) = name.rsplit_once('_').unwrap();
        touches.entry(touch.into()).or_default().insert(round.into(), features.collect());
    }
    let finger = |touch: &str| touch.rsplit_once('_').unwrap().1.to_owned();
    println!("needed: {NEEDED_HITS} comparisons of {THRESHOLD}; the first picture round of each touch is tested");
    for limit in [8, 10, 12, 15, 20, 25] {
        let (mut own, mut own_ok, mut other, mut other_ok, mut highest) = (0, 0, 0, 0, 0);
        for (probe, rounds) in &touches {
            for enrolled in ["a", "b", "c"] {
                // Up to five other touches of this finger, one picture each, like an enrollment.
                let others = touches.iter().filter(|(t, _)| *t != probe && finger(t) == enrolled);
                let pictures: Vec<_> = others.take(5).map(|(_, r)| r.values().last().unwrap().last().unwrap()).collect();
                let mut hits = 0;
                for picture in rounds.values().next().unwrap() {
                    for saved in &pictures {
                        let score = picture.score(saved).unwrap();
                        hits += u32::from(score >= limit);
                        if finger(probe) != enrolled {
                            highest = highest.max(score);
                        }
                    }
                }
                let accepted = usize::from(hits >= NEEDED_HITS);
                if finger(probe) == enrolled {
                    (own, own_ok) = (own + 1, own_ok + accepted);
                } else {
                    (other, other_ok) = (other + 1, other_ok + accepted);
                }
            }
        }
        println!("limit {limit:2}: own finger accepted {own_ok} of {own}, other finger accepted {other_ok} of {other}, highest other score {highest}");
    }
}
