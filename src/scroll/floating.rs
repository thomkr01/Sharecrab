//! Things that stay at their place in the view while the page moves under them, like a button that goes back to
//! the top, a question about cookies, or a film in a corner. Joined as they are, they would be in the long picture
//! once for each step.

use image::RgbaImage;
use std::ops::Range;

/// Room around one, for its shadow.
const AROUND: usize = 24;
/// A square of the view that is looked at as one.
const TILE: usize = 16;
/// Parts of one thing are at most so far above one another.
const GAP: usize = 3 * TILE;
/// So many pixels of one that stay make it a part of something: a sign can be thin.
const ENOUGH: usize = 12;
/// So many of one that goes on by itself make it a part of a film.
const FILM: usize = TILE * TILE * 3 / 4;

/// Where something stays in the view: for each row from `lo` on, the columns of each square, as bits.
#[derive(Clone, Default)]
pub struct Stays {
    lo: usize,
    wide: usize,
    rows: Vec<u16>,
}

impl Stays {
    /// Of what these squares hold. A thing can end a few pixels inside the next one, where nothing tells it. So what is
    /// beside it there and doesn't change is its too.
    fn new(last: &RgbaImage, next: &RgbaImage, (lo, hi): (usize, usize), its: &[bool]) -> Self {
        let wide = (next.width() as usize).div_ceil(TILE);
        let mut all = Stays { lo, wide, rows: (0..wide * (hi - lo)).map(|i| if its[i / wide / TILE * wide + i % wide] { u16::MAX } else { 0 }).collect() };
        let near = |(x, y): (usize, usize)| (y.saturating_sub(1)..=y + 1).any(|y| (x.saturating_sub(1)..(x + 2).min(wide)).any(|x| its.get(y * wide + x) == Some(&true)));
        let squares: Vec<_> = (0..its.len()).map(|i| (i % wide, i / wide)).filter(|at| !its[at.1 * wide + at.0] && near(*at)).collect();
        // (Up and down first, then to the sides: so the corners are reached.)
        for (right, down) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            for (n, (x, y)) in squares.iter().flat_map(|at| (0..TILE).map(move |n| (n, *at))) {
                let inside = |far: usize, way: isize| if way > 0 { far } else { TILE - 1 - far };
                for far in 0..TILE {
                    let (x, y) = if down == 0 { (x * TILE + inside(far, right), lo + y * TILE + n) } else { (x * TILE + n, lo + y * TILE + inside(far, down)) };
                    let from = x.checked_add_signed(-right).zip(y.checked_add_signed(-down));
                    let goes_on = x < next.width() as usize && y < hi && from.is_some_and(|(x, y)| all.has(x, y));
                    if !goes_on || last.get_pixel(x as u32, y as u32) != next.get_pixel(x as u32, y as u32) {
                        break;
                    }
                    all.rows[(y - lo) * wide + x / TILE] |= 1 << (x % TILE);
                }
            }
        }
        all
    }

    /// With what stayed before, as far as it is still the same: the even middle of a thing doesn't tell each time.
    pub fn with(mut self, before: &Stays, last: &RgbaImage, next: &RgbaImage) -> Self {
        for i in 0..self.rows.len() {
            let (x, y) = (i % self.wide, self.lo + i / self.wide);
            let more = before.bits(x, y) & !self.rows[i];
            if more == 0 {
                continue;
            }
            let same = |n: usize| x * TILE + n < next.width() as usize && last.get_pixel((x * TILE + n) as u32, y as u32) == next.get_pixel((x * TILE + n) as u32, y as u32);
            self.rows[i] |= (0..TILE).filter(|n| more >> n & 1 == 1 && same(*n)).fold(0, |bits, n| bits | 1 << n);
        }
        self
    }

    /// What of it is still the same.
    pub fn still(&self, last: &RgbaImage, next: &RgbaImage) -> Self {
        Stays { lo: self.lo, wide: self.wide, rows: vec![0; self.rows.len()] }.with(self, last, next)
    }

    /// Only what is in these rows.
    pub fn keep(&mut self, rows: Range<usize>) {
        let gone = |i: usize| !rows.contains(&(self.lo + i / self.wide));
        (0..self.rows.len()).filter(|i| gone(*i)).for_each(|i| self.rows[i] = 0);
    }

    /// Those of one square in this row.
    fn bits(&self, x: usize, y: usize) -> u16 {
        if y < self.lo || x >= self.wide { 0 } else { self.rows.get((y - self.lo) * self.wide + x).copied().unwrap_or(0) }
    }

    fn has(&self, x: usize, y: usize) -> bool {
        self.bits(x / TILE, y) >> (x % TILE) & 1 == 1
    }

    /// Something stays in these columns of this row.
    pub fn is_in(&self, mut x: Range<usize>, y: usize) -> bool {
        x.any(|x| self.has(x, y))
    }

    /// The columns of `x` in this row where nothing stays.
    pub fn free(&self, x: Range<usize>, y: usize) -> Vec<Range<usize>> {
        let free: Vec<usize> = x.filter(|x| !self.has(*x, y)).collect();
        free.chunk_by(|a, b| a + 1 == *b).map(|run| run[0]..run[run.len() - 1] + 1).collect()
    }
}

/// Columns and rows of the view: from, and up to but not with.
#[derive(Clone, Copy)]
struct Area {
    x: (usize, usize),
    y: (usize, usize),
}

impl Area {
    /// Above or below one another, whatever is between them. (A plain part of a thing can be missing beside.)
    fn in_line(&self, other: &Area) -> bool {
        self.x.0 <= other.x.1 + TILE && other.x.0 <= self.x.1 + TILE
    }

    fn has(&self, other: &Area) -> bool {
        self.x.0 <= other.x.0 && other.x.1 <= self.x.1 && self.y.0 <= other.y.0 && other.y.1 <= self.y.1
    }

    fn with(&self, other: &Area) -> Area {
        Area { x: (self.x.0.min(other.x.0), self.x.1.max(other.x.1)), y: (self.y.0.min(other.y.0), self.y.1.max(other.y.1)) }
    }
}

type Pixels<'a> = &'a [[u8; 4]];

fn row(img: &RgbaImage, y: usize) -> Pixels<'_> {
    let w = img.width() as usize;
    &img.as_raw().as_chunks().0[y * w..(y + 1) * w]
}

/// What tells of a thing in a square of one row: so many pixels do.
#[derive(Clone, Copy, Default)]
struct Tells {
    /// It stays there for sure: the page moves beside it.
    page: u8,
    /// An edge that stays is there. One bit for each column.
    edge: u16,
    /// Something is drawn there: the pixel beside it, below or above is another one, and stays too.
    drawn: u8,
    /// It isn't where the page would have it. So is the empty page that a thing covered before, or covers next.
    stays: u8,
    /// It changed, and the page doesn't say how.
    film: u8,
    /// All of it is as it was.
    same: bool,
    /// The columns where a line that goes down could be: there it stays, and the next pixel is another one.
    line: u16,
}

/// The same of all of a square.
#[derive(Clone, Default)]
struct Square {
    page: usize,
    edges: usize,
    columns: u16,
    drawn: usize,
    stays: usize,
    film: usize,
    /// So many of its rows changed.
    changed: usize,
    /// The columns without a line that goes all the way down.
    no_line: u16,
}

impl Square {
    fn add(&mut self, row: &Tells) {
        self.page += usize::from(row.page);
        self.edges += row.edge.count_ones() as usize;
        self.columns |= row.edge;
        self.drawn += usize::from(row.drawn);
        self.stays += usize::from(row.stays);
        self.film += usize::from(row.film);
        self.changed += usize::from(!row.same);
        self.no_line |= !row.line;
    }

    fn edges(&self) -> usize {
        // (Where a line of text ends, a few columns look like an edge. That of a thing goes on for some more.)
        let on = [1, 2, 4].iter().fold(self.columns, |on, by| on & on >> by);
        if on != 0 { self.edges } else { 0 }
    }
}

/// The squares across in row `y`.
fn in_a_row([last, next]: [&RgbaImage; 2], y: usize, (lo, hi): (usize, usize), dy: i32) -> Vec<Tells> {
    let w = next.width() as usize;
    let mut squares = vec![Tells::default(); w.div_ceil(TILE)];
    let at = |y: i64| usize::try_from(y).ok().filter(|y| (lo..hi).contains(y));
    let both = |y: i64| at(y).map(|y| [row(last, y), row(next, y)]);
    let (here, dy) = (y as i64, i64::from(dy));
    let [a, b] = [row(last, y), row(next, y)];
    squares.iter_mut().zip(a.chunks(TILE).zip(b.chunks(TILE))).for_each(|(square, (a, b))| square.same = a == b);
    for x in 0..w - 1 {
        squares[x / TILE].line |= u16::from(a[x] == b[x] && a[x + 1] == b[x + 1] && a[x] != a[x + 1]) << (x % TILE);
    }
    // What is in the last picture here goes to one side, and what the next one has here comes from the other. And beyond
    // these, whether the page went on there.
    let (to, from) = (both(here - dy), both(here + dy));
    let (beyond_to, beyond_from) = (at(here - 2 * dy).map(|y| row(next, y)), at(here + 2 * dy).map(|y| row(last, y)));
    let beside = [both(here - 1), both(here + 1)];
    // (Most rows are only page.)
    if to.is_none_or(|to| to[1] == a) && from.is_none_or(|from| from[0] == b) {
        return squares;
    }
    // (Lines of text are the same in single places by chance.)
    let same = |[a, b]: [Pixels; 2], x: Range<usize>| a[x.clone()] == b[x];
    let mut still = [false; 2];
    let beside_it = |x: usize, one: [u8; 4]| x + 1 < w && a[x + 1] == b[x + 1] && a[x + 1] != one;
    for x in 0..w {
        if x % TILE == 0 {
            still = beside.map(|row| squares[x / TILE].same && row.is_some_and(|row| same(row, x..(x + TILE).min(w))));
        }
        let square = &mut squares[x / TILE];
        let (a, b) = (a[x], b[x]);
        if a != b {
            let other = |side: Option<[u8; 4]>, one: [u8; 4]| side.is_none_or(|side| side != one);
            let known = to.is_some() || from.is_some();
            square.film += u8::from(known && other(to.map(|to| to[1][x]), a) && other(from.map(|from| from[0][x]), b));
            continue;
        }
        // (If it is only there that the page looks like this no more, something came up over it, and nothing stays yet.)
        let not = |side: Option<[Pixels; 2]>| side.is_some_and(|side| side[0][x] != a && side[1][x] != a);
        let (not_to, not_from) = (not(to), not(from));
        if !not_to && !not_from {
            continue;
        }
        square.stays += 1;
        let moves = |side: Option<[Pixels; 2]>| side.is_some_and(|side| side[0][x] != side[1][x]);
        let edge = beside.iter().zip(still).any(|(row, still)| still && row.is_some_and(|row| row[0][x] != a));
        let page = not_to && moves(to) && to.zip(beyond_to).is_some_and(|(to, beyond)| to[0][x] == beyond[x])
            || not_from && moves(from) && from.zip(beyond_from).is_some_and(|(from, beyond)| from[1][x] == beyond[x]);
        square.page += u8::from(page);
        square.drawn += u8::from(edge || beside_it(x, a));
        square.edge |= u16::from(edge && !page) << (x % TILE);
    }
    squares
}

/// What stays in the rows `lo..hi` while the page moves by `dy` from `last` to `next`, and how many of these rows have
/// something of it in them, from the edge where the page comes into the view. A thing that is further from there than
/// `most`, the longest step so far, is never in new rows: it is in the long picture where it was first, and stays so.
pub fn over(last: &RgbaImage, next: &RgbaImage, (lo, hi): (usize, usize), dy: i32, most: usize) -> (Stays, usize) {
    let w = next.width() as usize;
    let wide = w.div_ceil(TILE);
    let all: Vec<usize> = (lo..hi).collect();
    let rows = crate::cores::parts(&all, (1usize << 17).div_ceil(w), |_, some| some.iter().flat_map(|y| in_a_row([last, next], *y, (lo, hi), dy)).collect());
    let mut squares = vec![Square::default(); wide * (hi - lo).div_ceil(TILE)];
    for (n, some) in rows.iter().enumerate() {
        squares[n / wide / TILE * wide + n % wide].add(some);
    }
    // The squares where the page of this one was or goes.
    let beside = |i: usize, dy: i32| {
        let (x, y) = (i % wide, (i / wide * TILE) as i32 + dy);
        [y, y + TILE as i32 - 1].into_iter().filter_map(|y| usize::try_from(y).ok()).filter(|y| *y < hi - lo).map(move |y| y / TILE * wide + x)
    };
    // (Where a thing covers the page next, or did before, the ends of lines can look like a few edges. The thing has many.)
    let there = |i: usize| {
        let one = &squares[i];
        let more = |of: usize| squares[of].edges() >= one.edges() * 6;
        one.page >= ENOUGH || one.page + one.edges() >= ENOUGH && !beside(i, dy).chain(beside(i, -dy)).any(more)
    };
    let sure: Vec<bool> = (0..squares.len()).map(there).collect();
    // (With what is beside them: of a round thing, a square can have only a little.)
    let around = |i: usize| {
        let (x, y) = (i % wide, i / wide);
        (y.saturating_sub(1)..=y + 1).any(|y| (x.saturating_sub(1)..(x + 2).min(wide)).any(|x| sure.get(y * wide + x) == Some(&true)))
    };
    let mut its: Vec<bool> = (0..squares.len()).map(|i| sure[i] || squares[i].stays >= ENOUGH && around(i)).collect();
    // (And what is drawn next to it and stays, however far that goes on: at a small step, a high thing covers itself.)
    let mut ends: Vec<usize> = (0..its.len()).filter(|i| its[*i]).collect();
    while let Some(i) = ends.pop() {
        let (x, y) = (i % wide, i / wide);
        for next in (y.saturating_sub(1)..=y + 1).flat_map(|y| (x.saturating_sub(1)..(x + 2).min(wide)).map(move |x| y * wide + x)) {
            if squares.get(next).is_some_and(|one| one.stays >= ENOUGH && one.drawn >= ENOUGH) && !its[next] {
                its[next] = true;
                ends.push(next);
            }
        }
    }
    // (One that is lower than the step lies apart from the places that it covers next or did before.)
    let by = dy.unsigned_abs() as usize;
    for x in 0..wide {
        let column: Vec<usize> = (x..squares.len()).step_by(wide).filter(|i| its[*i] || squares[*i].stays >= ENOUGH).collect();
        for run in column.chunk_by(|a, b| a + wide == *b).filter(|run| run.len() * TILE <= by + TILE && run.iter().any(|i| sure[*i])) {
            run.iter().for_each(|i| its[*i] = true);
        }
    }
    // (Parts of one thing are near each other. Or its sides go on between them, or an even part of it that is as wide.)
    let is_one = |f: &Area, one: &Area| {
        let (between, both) = ((f.y.1.min(one.y.1) - lo) / TILE..(f.y.0.max(one.y.0) - lo) / TILE, f.with(one));
        let across = both.x.0 / TILE..both.x.1.div_ceil(TILE);
        let shared = f.x.1.min(one.x.1).saturating_sub(f.x.0.max(one.x.0));
        let side = |x: usize| between.clone().all(|y| squares[y * wide + x].no_line != u16::MAX);
        // (Its edges are somewhere in the first and in the last square.)
        let even = |x: &usize| (between.start + 1..between.end.saturating_sub(1)).all(|y| squares[y * wide + x].changed == 0);
        f.in_line(one)
            && (between.len() * TILE <= GAP
                || (across.start.saturating_sub(1)..(across.end + 1).min(wide)).any(side)
                || shared * 4 >= (both.x.1 - both.x.0) * 3 && across.clone().filter(even).count() * 2 >= across.len())
    };
    let mut found: Vec<Area> = Vec::new();
    let place = |i: usize| {
        let (x, y) = (i % wide * TILE, lo + i / wide * TILE);
        Area { x: (x, (x + TILE).min(w)), y: (y, (y + TILE).min(hi)) }
    };
    let add = |found: &mut Vec<Area>, mut one: Area| {
        while let Some(at) = found.iter().position(|f| is_one(f, &one)) {
            one = one.with(&found.swap_remove(at));
        }
        found.push(one);
    };
    (0..squares.len()).filter(|i| its[*i]).for_each(|i| add(&mut found, place(i)));
    // (Under a thing that stays, nobody sees if the page went on there.)
    let seen = |i: usize| !found.iter().any(|f| f.has(&place(i)));
    let film: Vec<bool> = (0..squares.len()).map(|i| squares[i].film >= FILM && [dy, -dy].iter().any(|dy| beside(i, *dy).filter(|i| seen(*i)).count() == 2)).collect();
    (0..squares.len()).filter(|i| film[*i]).for_each(|i| add(&mut found, place(i)));
    // (Of an even box with a shadow, only the two corners at its end can tell. Together they are as wide as the rest of it.)
    let corners = |found: &[Area]| {
        let ends = |f: &Area, a: &Area, b: &Area| a.y.0 < b.y.1 && b.y.0 < a.y.1 && f.in_line(a) && f.in_line(b) && is_one(f, &a.with(b));
        let pairs = (0..found.len()).flat_map(|b| (0..b).map(move |a| [a, b]));
        pairs.into_iter().find(|two| (0..found.len()).any(|f| !two.contains(&f) && ends(&found[f], &found[two[0]], &found[two[1]])))
    };
    while let Some([a, b]) = corners(&found) {
        let (b, a) = (found.swap_remove(b), found.swap_remove(a));
        add(&mut found, a.with(&b));
    }
    let high = hi - lo;
    // What is drawn and stays, with nothing beside it that moves. (The page that a thing covers next, or did before, looks like
    // a part of it. But there, all is even or it moves.)
    let still = |i: usize| if squares[i].changed <= TILE / 4 { squares[i].drawn } else { 0 };
    // Counted from the edge where the page comes in: where each begins and ends, for sure and with what is around it.
    let reach = |one: &Area| {
        let across = || one.x.0 / TILE..one.x.1.div_ceil(TILE);
        let any = |y: &usize, has: &dyn Fn(usize, Tells) -> bool| across().any(|x| has((y - lo) / TILE * wide + x, rows[(y - lo) * wide + x]));
        let its = |y: &usize| any(y, &|i, row| its[i] && row.stays > 0 || film[i] && row.film > 0);
        let sure = |y: &usize| any(y, &|i, row| sure[i] && still(i) >= ENOUGH && (row.page > 0 || row.edge > 0) || film[i] && row.film > 0);
        let ends = |has: &dyn Fn(&usize) -> bool| {
            let (first, last) = ((one.y.0..one.y.1).find(has).unwrap_or(one.y.0), (one.y.0..one.y.1).rfind(has).unwrap_or(one.y.1 - 1));
            if dy > 0 { (hi - 1 - last, hi - first) } else { (first - lo, last + 1 - lo) }
        };
        (ends(&sure), ends(&its))
    };
    // (What ends near the other edge is a list at the side of the page: it stays whole.)
    let is_new = |sure: &(usize, usize), its: &(usize, usize)| its.0 < most + super::EDGE && high - sure.1 >= next.height() as usize / 6;
    let (new, left): (Vec<_>, Vec<_>) = found.iter().map(|one| (one, reach(one))).partition(|(_, (sure, its))| is_new(sure, its));
    let drawn = |one: &Area| {
        let of = (0..squares.len()).filter(|i| (its[*i] || film[*i]) && one.has(&place(*i)));
        of.map(|i| still(i) + squares[i].film).sum::<usize>()
    };
    // (Where a thing that is left alone covers the page next, or did before, an empty part of the page looks like a thing too.
    // But less is drawn there, and it is no higher.)
    let shows = |one: &Area, its: (usize, usize)| {
        let as_high = |other: &Area| other.y.1 - other.y.0 + 2 * TILE >= one.y.1 - one.y.0;
        left.iter().any(|(other, (_, (from, end)))| other.in_line(one) && as_high(other) && *from < its.1 + by && *end > its.0 + by && drawn(other) > drawn(one))
    };
    let new: Vec<_> = new.into_iter().filter(|(one, (_, its))| !shows(one, *its)).collect();
    // (What is even between two edges of a thing is its too. At its sides, the page can move in the same squares.)
    for sides in [false, true] {
        for x in 0..wide {
            let mut edge = None;
            for i in (x..squares.len()).step_by(wide) {
                let goes_on = if sides { x > 0 && its[i - 1] || x + 1 < wide && its[i + 1] } else { squares[i].stays >= ENOUGH || squares[i].changed == 0 };
                if its[i] {
                    edge.replace(i).into_iter().for_each(|edge| (edge..i).step_by(wide).for_each(|i| its[i] = true));
                } else if !goes_on {
                    edge = None;
                }
            }
        }
    }
    let all = new.iter().map(|(_, (_, (_, to)))| *to).max().unwrap_or(0);
    // (With more rows than that, a part of what is left alone would come in too.)
    let room = left.iter().filter(|(_, (_, (from, _)))| *from >= all + by).map(|(_, (_, (from, _)))| from - by).min().unwrap_or(high);
    (Stays::new(last, next, (lo, hi), &its), if all > 0 { (all + AROUND).min(room) } else { 0 })
}
