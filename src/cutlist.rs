//! What's kept of a video, as a list of pieces: split, delete, trim, silence, and undo of all that.
//! It knows nothing about windows or files. Times are in seconds.
//!
//! "Source" time is the file's own. The "line" is the pieces that weren't deleted, end to end: what a
//! time line draws. The "result" is the part of the line between the two trim handles: what's saved.

use crate::mixfirst::Layout;

/// The shortest piece there is, and the shortest result.
pub const SHORT: f64 = 0.1;

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Piece {
    /// From and to, in source time.
    pub from: f64,
    pub to: f64,
    /// The sound tracks that are silent in it, a bit each.
    pub silent: u32,
}

/// One sound track, over the whole video.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Row {
    /// 1 is as it is.
    pub volume: f32,
    pub muted: bool,
}

impl Row {
    /// How loud it's heard and saved.
    pub fn heard(&self) -> f32 {
        if self.muted {
            0.
        } else {
            self.volume
        }
    }
}

/// All that undo takes back.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct State {
    pieces: Vec<Piece>,
    /// Where the result starts and ends, in source time.
    start: f64,
    end: f64,
    rows: Vec<Row>,
    /// The part of the picture that's kept (left, top, right, bottom; 0 to 1).
    pub crop: Option<[f32; 4]>,
}

/// How loud each sound track is at each time of the file, for whoever plays it.
#[derive(Default, Debug)]
pub struct Gains {
    volumes: Vec<f32>,
    /// From, to, and the tracks that are silent there.
    silent: Vec<(f64, f64, u32)>,
    /// The others are only there to choose from.
    only_first: bool,
}

impl Gains {
    /// 1 is as it is.
    pub fn gain(&self, track: usize, at: f64) -> f32 {
        if self.only_first && track > 0 || self.silent.iter().any(|s| at >= s.0 && at < s.1 && s.2 >> track.min(31) & 1 == 1) {
            return 0.;
        }
        self.volumes.get(track).copied().unwrap_or(1.)
    }
}

/// `Gains` that change while the video plays.
pub type Levels = std::sync::Arc<crate::locks::Mutex<Gains>>;

#[derive(Debug)]
pub struct CutList {
    now: State,
    undo: Vec<State>,
    redo: Vec<State>,
    /// How it was when the drag that's going on began.
    held: Option<State>,
    /// How the file's sound tracks belong together.
    pub layout: Layout,
}

impl CutList {
    pub fn new(length: f64, tracks: usize) -> CutList {
        let length = length.max(SHORT);
        let now = State {
            pieces: vec![Piece { from: 0., to: length, silent: 0 }],
            start: 0.,
            end: length,
            rows: vec![Row { volume: 1., muted: false }; tracks],
            crop: None,
        };
        CutList { now, undo: Vec::new(), redo: Vec::new(), held: None, layout: Layout::Together }
    }

    /// What to keep of an edit that isn't saved.
    pub fn state(&self) -> &State {
        &self.now
    }

    /// Go on with a kept edit of the same video, as one step that undo takes back. Whether it fits.
    pub fn go_on(&mut self, kept: State) -> bool {
        let (whole, end) = (kept.rows.len() == self.now.rows.len(), self.now.end + SHORT);
        let fits = whole && !kept.pieces.is_empty() && kept.pieces.iter().all(|p| p.from >= 0. && p.from < p.to && p.to <= end) && kept.start < kept.end;
        if fits {
            self.change(|s| *s = kept);
        }
        fits
    }

    pub fn pieces(&self) -> &[Piece] {
        &self.now.pieces
    }

    pub fn rows(&self) -> &[Row] {
        &self.now.rows
    }

    pub fn crop(&self) -> Option<[f32; 4]> {
        self.now.crop
    }

    pub fn gains(&self) -> Gains {
        let volumes: Vec<f32> = self.now.rows.iter().map(Row::heard).collect();
        Gains {
            only_first: self.layout.only_first(&volumes),
            volumes,
            silent: self.now.pieces.iter().filter(|p| p.silent != 0).map(|p| (p.from, p.to, p.silent)).collect(),
        }
    }

    /// Whether the first sound is heard alone, as the others are only there to choose from.
    pub fn only_first(&self) -> bool {
        self.now.rows.len() > 1 && self.gains().only_first
    }

    /// How long the line is.
    pub fn line_length(&self) -> f64 {
        self.now.pieces.iter().map(|p| p.to - p.from).sum()
    }

    /// How much of a piece is between the trim handles.
    pub fn stays(&self, index: usize) -> f64 {
        let p = self.now.pieces[index];
        (p.to.min(self.now.end) - p.from.max(self.now.start)).max(0.)
    }

    /// Where a piece starts on the line.
    pub fn piece_at(&self, index: usize) -> f64 {
        self.now.pieces[..index].iter().map(|p| p.to - p.from).sum()
    }

    /// The piece at a place on the line.
    pub fn piece_on(&self, line: f64) -> usize {
        let mut left = line;
        for (i, p) in self.now.pieces.iter().enumerate() {
            left -= p.to - p.from;
            if left < 0. {
                return i;
            }
        }
        self.now.pieces.len() - 1
    }

    /// The source time at a place on the line.
    pub fn source_of(&self, line: f64) -> f64 {
        let i = self.piece_on(line);
        let p = self.now.pieces[i];
        (p.from + line - self.piece_at(i)).clamp(p.from, p.to)
    }

    /// Where a source time is on the line. A deleted one is where what followed it now starts.
    pub fn line_of(&self, source: f64) -> f64 {
        let mut before = 0.;
        for p in &self.now.pieces {
            if source < p.to {
                return before + (source - p.from).max(0.);
            }
            before += p.to - p.from;
        }
        before
    }

    /// The trim handles, on the line.
    pub fn trimmed(&self) -> (f64, f64) {
        (self.line_of(self.now.start), self.line_of(self.now.end))
    }

    /// The source times the result is made of, in order, with what's silent in each. Pieces that
    /// follow each other alike are one.
    pub fn kept(&self) -> Vec<Piece> {
        let mut kept: Vec<Piece> = Vec::new();
        for p in &self.now.pieces {
            let (from, to) = (p.from.max(self.now.start), p.to.min(self.now.end));
            if to - from <= 1e-6 {
                continue;
            }
            match kept.last_mut() {
                Some(last) if last.silent == p.silent && from - last.to < 1e-6 => last.to = to,
                _ => kept.push(Piece { from, to, silent: p.silent }),
            }
        }
        kept
    }

    /// How long the result is.
    pub fn length(&self) -> f64 {
        self.kept().iter().map(|p| p.to - p.from).sum()
    }

    /// Where a source time comes in the result.
    pub fn result_of(&self, source: f64) -> f64 {
        let (start, end) = self.trimmed();
        (self.line_of(source) - start).clamp(0., end - start)
    }

    /// Where playing goes on from `source`: there if it's kept, else where the next kept part
    /// starts. `None` after the last.
    pub fn goes_on(&self, source: f64) -> Option<f64> {
        self.kept().iter().find(|p| source < p.to - 1e-6).map(|p| source.max(p.from))
    }

    /// The end of the kept part that `source` is in.
    pub fn stops(&self, source: f64) -> Option<f64> {
        self.kept().iter().find(|p| source >= p.from - 1e-6 && source < p.to - 1e-6).map(|p| p.to)
    }

    /// Cut the piece at a place on the line in two. Not so near an edge that a part would be too short.
    pub fn split(&mut self, line: f64) -> bool {
        let i = self.piece_on(line);
        let at = self.source_of(line);
        let p = self.now.pieces[i];
        if at - p.from < SHORT || p.to - at < SHORT {
            return false;
        }
        self.step(|s| {
            s.pieces[i].to = at;
            s.pieces.insert(i + 1, Piece { from: at, ..p });
        });
        true
    }

    /// Take a piece out; the rest closes up. Not when nothing worth saving would be left.
    pub fn delete(&mut self, index: usize) -> bool {
        let Some(without) = self.without(index) else { return false };
        self.step(|s| *s = without);
        true
    }

    /// Whether something is left to keep without that piece.
    pub fn can_delete(&self, index: usize) -> bool {
        self.without(index).is_some()
    }

    fn without(&self, index: usize) -> Option<State> {
        if index >= self.now.pieces.len() {
            return None;
        }
        let mut without = CutList { now: self.now.clone(), undo: Vec::new(), redo: Vec::new(), held: None, layout: self.layout };
        without.now.pieces.remove(index);
        (without.length() >= SHORT).then_some(without.now)
    }

    /// Silence one sound track in one piece, or bring it back.
    pub fn silence(&mut self, index: usize, track: usize) -> bool {
        if index >= self.now.pieces.len() || track >= self.now.rows.len().min(32) {
            return false;
        }
        self.step(|s| s.pieces[index].silent ^= 1 << track);
        true
    }

    /// Move the start of the result to a place on the line.
    pub fn trim_start(&mut self, line: f64) {
        let (_, end) = self.trimmed();
        let at = self.source_of(line.clamp(0., (end - SHORT).max(0.)));
        self.change(|s| s.start = at);
    }

    /// Move its end.
    pub fn trim_end(&mut self, line: f64) {
        let (start, _) = self.trimmed();
        let line = line.clamp((start + SHORT).min(self.line_length()), self.line_length());
        // (At a seam it's the end of the piece before, not the start of the one after.)
        let i = self.piece_on((line - 1e-6).max(0.));
        let p = self.now.pieces[i];
        let at = (p.from + line - self.piece_at(i)).clamp(p.from, p.to);
        self.change(|s| s.end = at);
    }

    pub fn set_row(&mut self, track: usize, row: Row) {
        if track < self.now.rows.len() {
            self.change(|s| s.rows[track] = Row { volume: row.volume.clamp(0., 2.), ..row });
        }
    }

    pub fn set_crop(&mut self, crop: Option<[f32; 4]>) {
        self.change(|s| s.crop = crop);
    }

    /// A drag begins: all its changes are one step back.
    pub fn hold(&mut self) {
        self.held.get_or_insert_with(|| self.now.clone());
    }

    /// The drag is over.
    pub fn let_go(&mut self) {
        if let Some(before) = self.held.take() {
            if before != self.now {
                self.undo.push(before);
                self.redo.clear();
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Whether anything is other than in the file.
    pub fn changed(&self) -> bool {
        // (What was before a drag that is still held isn't a step yet.)
        self.undo.first().or(self.held.as_ref()).is_some_and(|first| *first != self.now)
    }

    pub fn undo(&mut self) -> bool {
        let drags = self.held.is_some();
        self.let_go();
        let before = self.undo.pop().map(|before| self.redo.push(std::mem::replace(&mut self.now, before)));
        // (What is dragged after this is one step again.)
        self.held = drags.then(|| self.now.clone());
        before.is_some()
    }

    pub fn redo(&mut self) -> bool {
        let drags = self.held.is_some();
        self.let_go();
        let after = self.redo.pop().map(|after| self.undo.push(std::mem::replace(&mut self.now, after)));
        self.held = drags.then(|| self.now.clone());
        after.is_some()
    }

    /// A step of its own, also while something is dragged.
    fn step(&mut self, change: impl FnOnce(&mut State)) {
        let drags = self.held.is_some();
        self.let_go();
        self.change(change);
        self.held = drags.then(|| self.now.clone());
    }

    fn change(&mut self, change: impl FnOnce(&mut State)) {
        let before = self.held.is_none().then(|| self.now.clone());
        change(&mut self.now);
        if let Some(before) = before.filter(|b| *b != self.now) {
            self.undo.push(before);
            self.redo.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(l: &CutList) -> Vec<(f64, f64)> {
        l.kept().iter().map(|p| (p.from, p.to)).collect()
    }

    #[test]
    fn a_split_during_a_drag_is_a_step_of_its_own() {
        let mut l = CutList::new(10., 0);
        l.hold();
        l.trim_start(1.);
        assert!(l.split(5.));
        l.let_go();
        assert!(l.undo());
        assert_eq!((times(&l), l.pieces().len()), (vec![(1., 10.)], 1));
    }

    #[test]
    fn undo_in_the_middle_of_a_drag_leaves_one_step() {
        let mut l = CutList::new(10., 0);
        l.hold();
        l.trim_start(1.);
        assert!(l.undo());
        [2., 3., 4.].into_iter().for_each(|at| l.trim_start(at));
        l.let_go();
        assert!(l.undo());
        assert_eq!(times(&l), [(0., 10.)]);
    }

    #[test]
    fn split_twice_and_delete_the_middle() {
        let mut l = CutList::new(10., 0);
        assert!(l.split(3.) && l.split(5.) && !l.split(5.05) && !l.split(0.));
        assert_eq!(times(&l), [(0., 10.)], "splitting alone changes nothing that's saved");
        assert!(l.delete(1));
        assert_eq!(times(&l), [(0., 3.), (5., 10.)]);
        assert_eq!((l.line_length(), l.length()), (8., 8.));
        // The line has closed up.
        assert_eq!((l.source_of(2.), l.source_of(4.), l.line_of(6.), l.line_of(4.)), (2., 6., 4., 3.));
        assert_eq!((l.piece_on(2.), l.piece_on(3.), l.piece_at(1)), (0, 1, 3.));
        // Playing steps over what's gone.
        assert_eq!((l.stops(1.), l.goes_on(3.), l.goes_on(4.), l.goes_on(10.)), (Some(3.), Some(5.), Some(5.), None));
        assert!(l.delete(1));
        assert!(!l.delete(0), "the last one stays");
        assert_eq!(times(&l), [(0., 3.)]);
    }

    #[test]
    fn trim_handles_take_from_the_ends() {
        let mut l = CutList::new(10., 0);
        l.split(4.);
        l.trim_start(1.);
        l.trim_end(9.);
        assert_eq!(times(&l), [(1., 9.)]);
        assert_eq!((l.trimmed(), l.length(), l.result_of(5.), l.result_of(0.)), ((1., 9.), 8., 4., 0.));
        // Handles don't pass each other.
        l.trim_start(20.);
        assert!((l.length() - SHORT).abs() < 1e-9);
        l.trim_start(-1.);
        l.trim_end(-1.);
        assert!((l.length() - SHORT).abs() < 1e-9 && l.trimmed().0 == 0.);
        // At a seam the end belongs to the piece before it.
        let mut l = CutList::new(10., 0);
        l.split(3.);
        l.split(5.);
        l.delete(1);
        l.trim_end(3.);
        assert_eq!(times(&l), [(0., 3.)]);
        // Deleting what a handle is in: the result starts with what follows.
        let mut l = CutList::new(10., 0);
        l.split(4.);
        l.trim_start(2.);
        assert!(l.delete(0));
        assert_eq!((times(&l), l.trimmed()), (vec![(4., 10.)], (0., 6.)));
    }

    #[test]
    fn one_sound_piece_can_be_silent() {
        let mut l = CutList::new(10., 2);
        l.split(3.);
        l.split(5.);
        assert!(l.silence(1, 1) && !l.silence(1, 2) && !l.silence(9, 0));
        let kept = l.kept();
        assert_eq!(kept.iter().map(|p| (p.from, p.to, p.silent)).collect::<Vec<_>>(), [(0., 3., 0), (3., 5., 2), (5., 10., 0)]);
        assert_eq!(l.length(), 10., "picture and time stay");
        l.silence(1, 1);
        assert_eq!(l.kept().len(), 1);
        l.set_row(0, Row { volume: 0.5, muted: false });
        l.set_row(1, Row { volume: 3., muted: true });
        assert_eq!((l.rows()[0].heard(), l.rows()[1].heard(), l.rows()[1].volume), (0.5, 0., 2.));
    }

    #[test]
    fn everything_can_be_undone_and_done_again() {
        let mut l = CutList::new(10., 1);
        assert!(!l.changed() && !l.undo() && !l.redo());
        l.split(5.);
        l.delete(0);
        l.set_crop(Some([0.1, 0.1, 0.9, 0.9]));
        // A drag, however many places it passes, is one step.
        l.hold();
        for at in [1., 2., 3.] {
            l.trim_start(at);
        }
        l.let_go();
        assert_eq!(times(&l), [(8., 10.)]);
        assert!(l.undo());
        assert_eq!(times(&l), [(5., 10.)]);
        assert!(l.undo() && l.crop().is_none() && l.undo() && l.undo() && !l.undo());
        assert!(!l.changed());
        assert_eq!(times(&l), [(0., 10.)]);
        assert!(l.redo() && l.redo() && l.redo() && l.redo() && !l.redo());
        assert_eq!(times(&l), [(8., 10.)]);
        // A change after an undo drops what was undone; one that changes nothing is no step.
        l.undo();
        l.set_crop(l.crop());
        assert!(l.can_redo());
        l.set_crop(None);
        assert!(!l.can_redo() && l.can_undo());
    }

    /// Of tracks to choose from the first is heard alone, until it's muted.
    #[test]
    fn a_muted_first_sound_lets_the_others_be_heard() {
        let mut list = CutList::new(10., 3);
        let heard = |list: &CutList| [0, 1, 2].map(|track| list.gains().gain(track, 1.));
        assert_eq!((heard(&list), list.only_first()), ([1.; 3], false));
        list.layout = Layout::First;
        assert_eq!((heard(&list), list.only_first()), ([1., 0., 0.], true));
        list.now.rows[0].muted = true;
        assert_eq!((heard(&list), list.only_first()), ([0., 1., 1.], false));
    }

    #[test]
    fn a_drag_that_is_held_is_a_change() {
        let mut l = CutList::new(10., 0);
        l.hold();
        assert!(!l.changed());
        l.trim_start(2.);
        assert!(l.changed());
    }
}
