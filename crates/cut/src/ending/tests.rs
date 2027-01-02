//! Tests for the end of a canceled job, cut at every byte.

use craft_plotter::gpgl::silhouette::Generation;

use super::*;
use crate::Camm;

const HPGL: &str = "IN;\nSP1;\nPU0,0;\nPD40,0,40,40;\nPU80,0;\nPD80,40;\nPU;\nSP0;\n";
const DMPL: &str = ";:\nEC1\nA\nU0,0\nD40,0,40,40,0,40\nU80,0\nD80,40\nU0,0\n@\n";
const GPGL: &str = "!4\x03M10,10\x03D10,50\x03D50,50\x03M90,90\x03D90,130\x03M500,0\x03";
const SILHOUETTE: &str = "FN0\x03TB50,0\x03M10,10\x03D10,50\x03M90,90\x03D90,130\x03M500,0\x03SO0\x03";
const CAMM: &str = "IN;\r\nPA;\r\nPU0,0;\r\nPD40,0;\r\nPD40,40;\r\nPU;\r\n!PG;\r\n";
const MARKED: &str = "\x1bE\x1b%-12345X@PJL RESET\r\n@PJL DO CROPMARK 0,0,10,10,3;\r\n@PJL ENTER LANGUAGE = CAMMGL3\r\nIN;\r\nPA;\r\n\
                      PU0,0;\r\nPD40,0;\r\nPU;\r\n!PG;\r\n\x1b%-12345X@PJL RESET\r\n@PJL ENTER LANGUAGE = RESET\r\n";

/// What goes out of `job` when it is canceled after `sent` bytes.
fn ended(language: Language, job: &str, sent: usize) -> String {
    let Ending { at, then } = ending(language, job.as_bytes(), sent);
    assert!(at >= sent, "{sent}: a byte that was sent cannot be taken back");
    format!("{}{}", &job[..at], String::from_utf8(then).unwrap())
}

/// The commands of `text`, each of which must be whole.
fn commands(text: &str, end: char) -> Vec<&str> {
    assert!(text.ends_with(end), "{text:?}");
    text.split_terminator(end).map(|command| command.trim_end_matches('\r')).collect()
}

#[test]
fn nothing_is_sent_of_a_job_that_was_not_begun() {
    for language in Language::ALL {
        assert_eq!(ending(language, b"IN;\n", 0), Ending { at: 0, then: Vec::new() });
    }
}

#[test]
fn hpgl_ends_with_the_pen_up_and_put_away_after_any_byte() {
    for sent in 1..=HPGL.len() {
        let text = ended(Language::Hpgl, HPGL, sent);
        let out = commands(&text, '\n');
        assert_eq!(out[out.len() - 2..], ["PU;", "SP0;"], "{sent}: {text}");
        // The command that was begun is the last one of the job.
        let begun = HPGL[..sent].split_terminator('\n').count();
        assert_eq!(out.len(), (begun + 2).min(commands(HPGL, '\n').len()).max(begun), "{sent}: {text}");
        assert!(out.iter().take(begun).eq(commands(HPGL, '\n').iter().take(begun)), "{sent}: {text}");
        assert_eq!(out.iter().filter(|c| **c == "SP0;").count(), 1, "{sent}: {text}");
    }
    assert_eq!(ended(Language::Hpgl, HPGL, HPGL.len()), HPGL);
}

#[test]
fn dmpl_ends_after_a_whole_pair_and_goes_home() {
    for sent in 1..=DMPL.len() {
        let text = ended(Language::Dmpl, DMPL, sent);
        let out = commands(&text, '\n');
        assert_eq!(out[out.len() - 2..], ["U0,0", "@"], "{sent}: {text}");
        for points in out.iter().filter_map(|c| c.strip_prefix('D')) {
            let numbers: Vec<&str> = points.split(',').collect();
            assert!(numbers.len().is_multiple_of(2) && numbers.iter().all(|n| n.parse::<i64>().is_ok()), "{sent}: {text}");
            assert!(DMPL.contains(&format!("D{points}")), "{sent}: no other coordinate is sent: {text}");
        }
    }
    // One command can hold a whole path. It ends after the pair that was begun.
    let pairs: Vec<String> = (0..1000).map(|i| format!("{},{}", 10_000 + i, 20_000 + i)).collect();
    let job = format!("A\nD{}\nU0,0\n@\n", pairs.join(","));
    // `A`, a line feed and `D`, then 12 bytes for each pair with its comma.
    for (sent, whole) in [(4, 1), (14, 1), (15, 2), (16, 2), (3 + 12 * 500, 501), (3 + 12 * 999 + 2, 1000)] {
        let text = ended(Language::Dmpl, &job, sent);
        assert_eq!(text, format!("A\nD{}\nU0,0\n@\n", pairs[..whole].join(",")), "{sent}");
    }
}

#[test]
fn gpgl_lifts_the_head_at_the_last_point_that_was_sent() {
    for (language, job) in [(Language::Gpgl, GPGL), (Language::Silhouette(Generation::Cameo4), SILHOUETTE)] {
        for sent in 1..=job.len() {
            let at = ending(language, job.as_bytes(), sent).at;
            let text = ended(language, job, sent);
            let moves = |text: &str| -> Vec<String> { text.split('\x03').filter(|c| c.starts_with(['M', 'D'])).map(str::to_string).collect() };
            commands(&text, '\x03');
            let (of_the_job, all) = (moves(&job[..at]), moves(&text));
            let Some(last) = of_the_job.last() else {
                assert_eq!(text, job[..at], "{sent}: the head was not down yet");
                continue;
            };
            assert_eq!(all.last().unwrap(), &format!("M{}", &last[1..]), "{sent}: {text:?}");
            assert_eq!(all.len() - of_the_job.len(), usize::from(last.starts_with('D')), "{sent}: {text:?}");
        }
    }
}

#[test]
fn camm_lifts_the_head_and_closes_its_header() {
    const CLOSING: [&str; 2] = ["\x1b%-12345X@PJL RESET", "@PJL ENTER LANGUAGE = RESET"];
    for sent in 1..=CAMM.len() {
        let text = ended(Language::Camm(Camm::Gx24), CAMM, sent);
        let out = commands(&text, '\n');
        assert_eq!(out.iter().filter(|c| **c == "PU;").count(), 1, "{sent}: {text}");
        let feeds = sent > CAMM.find("!PG").unwrap();
        assert_eq!(out.last(), Some(&if feeds { "!PG;" } else { "PU;" }), "{sent}: {text}");
    }
    let entered = MARKED.find("IN;").unwrap();
    let begun = MARKED.find("@PJL ENTER LANGUAGE = CAMMGL3").unwrap();
    for sent in 1..=MARKED.len() {
        let text = ended(Language::Camm(Camm::GxPro), MARKED, sent);
        let out = commands(&text, '\n');
        assert_eq!(out[out.len() - 2..], CLOSING, "{sent}: {text:?}");
        assert!(out[..out.len() - 2].iter().all(|c| !CLOSING.contains(c)), "{sent}: {text:?}");
        // A begun line is finished, so the language is entered as soon as its line was begun.
        assert_eq!(out.contains(&"PU;"), sent > begun, "{sent}: {text:?}");
        if sent <= begun {
            assert!(text.len() < entered + CLOSING.concat().len() + 4, "{sent}: {text:?}");
        }
    }
}
