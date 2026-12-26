//! Finds tables in text that was read from a picture, by where the words stand. Each row becomes one line
//! with a tab between its cells: a spreadsheet makes cells of that, and in a note the row stays together.
//! Text in which no table is found stays exactly as the reader gave it. Both readers use this (ocr.rs
//! and textread.rs), so a table comes out the same on every system.
//!
//! A table is a block of lines where nothing crosses the space between the columns. Text in columns,
//! lists and code can look like that too, so `Grid::reads_like_a_table` says no to what reads like one of those.

use std::ops::Range;

/// A word, with where it starts and ends in the picture.
#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub left: f32,
    pub right: f32,
}

/// A line as the reader gave it. Without words (it isn't level) it is never in a table.
#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    pub words: Vec<Word>,
    pub top: f32,
    pub bottom: f32,
}

impl Line {
    /// From a reader whose places are those of the ink: "arc" is lower there than "Egg", and its middle is
    /// somewhere else. The letters tell which part of the line that is, so all lines come out alike.
    #[cfg(any(windows, test))]
    pub fn from_ink(text: String, words: Vec<Word>, top: f32, bottom: f32) -> Line {
        // Heights above the foot of the letters, in sizes of the type.
        const CAPITAL: f32 = 0.72;
        const SMALL: f32 = 0.53;
        const BELOW: f32 = -0.21;
        const HALF: f32 = 0.65;
        let has = |is: fn(char) -> bool| text.chars().any(is);
        let high = has(|c| !c.is_whitespace() && !"acegmnopqrsuvwxyz-–—.,:;_·•~=+<>*'\"".contains(c));
        let low = has(|c| "gjpqyQ,;()[]{}|".contains(c));
        // (Only signs such as a dash: nothing is known, but the middle is about right.)
        if !high && !has(char::is_alphanumeric) {
            return Line { text, words, top, bottom };
        }
        let (over, under) = (if high { CAPITAL } else { SMALL }, if low { BELOW } else { 0.0 });
        let size = (bottom - top) / (over - under);
        let middle = bottom + (under - CAPITAL / 2.0) * size;
        Line { text, words, top: middle - size * HALF, bottom: middle + size * HALF }
    }
}

/// Words closer than this belong together. (All sizes here are in heights of a line. A usual space is a
/// quarter.)
const SPACE: f32 = 0.42;
/// In half of the rows the space between two columns is wider than this. (Letters of one width have
/// spaces up to a half.)
const WIDE: f32 = 0.52;
/// The space between two columns that nothing may cross.
const GUTTER: f32 = 0.4;
/// A row that is further away than this belongs to the table only when it isn't much further than others.
const APART: f32 = 3.0;
const FURTHER: f32 = 2.5;
/// Text goes over several lines in a column when its lines are closer than this part of the smallest step from
/// row to row, and up to so many times that distance they are in one cell.
const WRAPPED: f32 = 0.9;
const LOOSE: f32 = 1.15;
/// A line that is closer than this to the next one is only half a line above it.
const HALF_A_LINE: f32 = 0.8;
/// What follows within so many usual steps goes on with a column, or with all of them.
const NEXT: f32 = 1.3;
const NEXT_ROW: f32 = 3.5;
/// What stands beside a cell is at most so many bands away.
const NEAR: usize = 4;
/// The middles of two cells of a row are not further apart.
const LEVEL: f32 = 0.25;
/// So many cells and so many bands are looked at, over and over, in search of tables. In a very long capture of
/// something else that ends it within a second or two; a full page needs a few thousand.
const MOST: usize = 300_000;
const MOST_BANDS: usize = 1_000_000;
const LEAST_ROWS: usize = 3;
/// How much of a table has something in it: with numbers in a column, and with only words.
const FILLED: f32 = 0.6;
const FILLED_WORDS: f32 = 0.9;
/// So much of a column has to stand in line with the other columns.
const IN_LINE: f32 = 0.8;
/// From so many words on, on average, a column is sentences. With fewer it can be a narrow column of a page:
/// then many lines start in the middle of a sentence.
const SENTENCE: f32 = 3.0;
const NARROW: f32 = 1.8;
const GOES_ON: f32 = 0.4;
/// The cells of a column start, end or have their middle at one place, up to this far apart, but for some.
const EDGE: f32 = 0.4;
const AT_EDGE: f32 = 0.7;

/// The lines of the text, with each table in the place of its first line.
pub fn rows(lines: Vec<Line>) -> Vec<String> {
    let cells = cells(&lines);
    let mut tables = Vec::new();
    find(&bands(&cells), &mut tables, &mut Left { cells: MOST, bands: MOST_BANDS });
    if tables.is_empty() {
        return lines.into_iter().map(|l| l.text).collect();
    }
    // Which table each cell is in.
    let mut taken: Vec<Option<usize>> = vec![None; cells.len()];
    for (n, table) in tables.iter().enumerate() {
        table.cells.iter().for_each(|&c| taken[c] = Some(n));
    }
    let mut out = Vec::new();
    let mut at = 0;
    for (n, line) in lines.into_iter().enumerate() {
        let own = at..at + cells[at..].iter().take_while(|c| c.line == n).count();
        at = own.end;
        if taken[own.clone()].iter().all(Option::is_none) {
            out.push(line.text);
            continue;
        }
        for c in own {
            match taken[c] {
                Some(table) => out.append(&mut tables[table].rows),
                None => out.push(cells[c].text.clone()),
            }
        }
    }
    out
}

/// Words that stand close together in one line.
#[derive(Clone, Debug)]
struct Cell {
    line: usize,
    text: String,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

impl Cell {
    fn join(&mut self, text: &str, right: f32) {
        self.text = format!("{} {text}", self.text);
        self.right = self.right.max(right);
    }

    fn middle(&self) -> f32 {
        (self.top + self.bottom) / 2.0
    }

    fn height(&self) -> f32 {
        self.bottom - self.top
    }

    /// Is this height, in or between cells like the other one, where the middle of this one is?
    fn level(&self, at: f32, other: &Cell) -> bool {
        (self.middle() - at).abs() < self.height().max(other.height()) * LEVEL
    }

    /// Do they stand side by side?
    fn beside(&self, other: &Cell) -> bool {
        self.level(other.middle(), other) && (self.right <= other.left || other.right <= self.left)
    }
}

fn cells(lines: &[Line]) -> Vec<Cell> {
    let mut cells: Vec<Cell> = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let space = (line.bottom - line.top) * SPACE;
        for (i, w) in line.words.iter().enumerate() {
            match cells.last_mut() {
                Some(c) if i > 0 && w.left - c.right < space => c.join(&w.text, w.right),
                _ => cells.push(Cell { line: n, text: w.text.clone(), left: w.left, right: w.right, top: line.top, bottom: line.bottom }),
            }
        }
    }
    cells
}

/// Cells that stand side by side, from left to right.
type Band<'a> = Vec<(usize, &'a Cell)>;

/// All cells, from top to bottom.
fn bands(cells: &[Cell]) -> Vec<Band<'_>> {
    let mut sorted: Vec<(usize, &Cell)> = cells.iter().enumerate().collect();
    sorted.sort_by(|a, b| a.1.middle().total_cmp(&b.1.middle()));
    let mut bands: Vec<Band> = Vec::new();
    for cell in sorted {
        // (Not only the last one: something beside the table can stand a little higher or lower.)
        match bands.iter_mut().rev().take(NEAR).find(|b| b.iter().all(|c| c.1.beside(cell.1))) {
            Some(band) => band.push(cell),
            None => bands.push(vec![cell]),
        }
    }
    for band in &mut bands {
        band.sort_by(|a, b| a.1.left.total_cmp(&b.1.left));
    }
    bands
}

struct Table {
    cells: Vec<usize>,
    rows: Vec<String>,
    /// How many cells it has, less one for each empty one: of several blocks the one with the most is the
    /// table. (With a list beside it, or lines above it, there are more empty ones.)
    worth: usize,
}

/// How much the search may still look at.
struct Left {
    cells: usize,
    bands: usize,
}

/// The largest table in these bands, and those above and below it.
fn find(bands: &[Band], tables: &mut Vec<Table>, left: &mut Left) {
    let mut best: Option<(Range<usize>, Table)> = None;
    for from in 0..bands.len() {
        for block in Block::from(bands, from, &mut left.bands).into_iter().rev() {
            let least = best.as_ref().map_or(0, |b| b.1.worth);
            let range = block.range.clone();
            let cells = bands[range.clone()].iter().map(Vec::len).sum::<usize>();
            if cells <= least || cells > left.cells {
                break;
            }
            left.cells -= cells;
            if let Some(table) = block.table().filter(|t| t.worth > least) {
                best = Some((range, table));
            }
        }
    }
    if let Some((range, table)) = best {
        tables.push(table);
        find(&bands[..range.start], tables, left);
        find(&bands[range.end..], tables, left);
    }
}

/// Bands that may be a table, which of all they are, and from where to where the columns are.
struct Block<'a> {
    all: &'a [Band<'a>],
    range: Range<usize>,
    columns: Vec<[f32; 2]>,
}

impl<'a> Block<'a> {
    /// All blocks that start with this band.
    fn from(bands: &'a [Band<'a>], from: usize, left: &mut usize) -> Vec<Block<'a>> {
        let mut blocks = Vec::new();
        // (Inside a table it can't start or end. In a long capture that leaves few blocks to look at.)
        let inside = |n: usize, other: usize, back: usize| {
            let step = |a: usize, b: usize| (bands[a][0].1.middle() - bands[b][0].1.middle()).abs();
            other < bands.len() && in_columns(&bands[n], &bands[other]) && back < bands.len() && step(n, other) <= step(n, back) * LOOSE
        };
        // (One cell alone: the first line of a cell that stands beside the middle of its lines.)
        let half_above = |b: &&[Band]| b[0].len() < 2 && b[1][0].1.middle() - b[0][0].1.middle() < b[0][0].1.height() * HALF_A_LINE;
        let first_line = || bands[from..].windows(2).take(NEAR).take_while(half_above).any(|b| b[1].len() > 1);
        if bands[from].len() < 2 && !first_line() || from > 0 && inside(from, from - 1, from + 1) {
            return blocks;
        }
        let mut columns: Vec<[f32; 2]> = Vec::new();
        let mut largest: f32 = 0.0;
        let (mut last, mut crossed) = (from, false);
        for (n, band) in bands.iter().enumerate().skip(from).take(*left) {
            *left -= 1;
            let height = band[0].1.height();
            let step = band[0].1.middle() - bands[last][0].1.middle();
            let apart = if n - from < 2 { APART * FURTHER } else { APART };
            if step > height * apart && step > largest * FURTHER {
                break;
            }
            // A line over several columns, as a heading in a table has. Two of them are text. (Columns with little
            // between them are the words of one column.)
            let over: Vec<usize> = touched(&columns, band[0].1).collect();
            if band.len() == 1 && over.windows(2).any(|n| columns[n[1]][0] - columns[n[0]][1] > height * SPACE * 2.0) {
                if crossed {
                    break;
                }
                crossed = true;
                continue;
            }
            for (_, cell) in band {
                add(&mut columns, cell, height * GUTTER);
            }
            if columns.len() < 2 && n > from {
                break;
            }
            largest = largest.max(step);
            (last, crossed) = (n, false);
            if n + 1 - from >= LEAST_ROWS && !inside(n, n + 1, n - 1) {
                blocks.push(Block { all: bands, range: from..n + 1, columns: columns.clone() });
            }
        }
        blocks
    }

    /// The table in it, without what only stands beside it (a list at the edge of a window).
    fn table(mut self) -> Option<Table> {
        while self.columns.len() > 1 {
            let grid = Grid::of(&self);
            let Some(odd) = grid.odd_column() else { return grid.table(self.goes_on(&grid)) };
            if odd != 0 && odd + 1 != self.columns.len() {
                return None;
            }
            self.columns.remove(odd);
        }
        None
    }

    /// How many columns go on above or below as if there was one more row. More than one: this is only a part of
    /// something. One: lists side by side do that, or a line under the table.
    fn goes_on(&self, grid: &Grid) -> usize {
        // The next cell in a column that starts or ends where the column does. How many usual steps away is the first?
        let steps = |n: usize, bands: &mut dyn Iterator<Item = usize>, end: Option<&Place>| {
            let edge = |c: &Cell| touched(&self.columns, c).count() == 1 && (0..2).any(|side| ([c.left, c.right][side] - self.columns[n][side]).abs() < c.height() * EDGE);
            // (Not a piece of a sentence that has a slightly wider space at the edge.)
            let next = bands.take(6).find_map(|b| self.all[b].iter().enumerate().find(|(at, c)| edge(c.1) && !runs_on(&self.all[b], *at)).map(|(_, c)| c));
            next.zip(end).map_or(f32::MAX, |(next, end)| (next.1.middle() - end.cell.middle()).abs() / median(&grid.steps(n)))
        };
        let above = (0..self.columns.len()).map(|n| steps(n, &mut (0..self.range.start).rev(), grid.column(n).next())).collect::<Vec<_>>();
        let below = (0..self.columns.len()).map(|n| steps(n, &mut (self.range.end..self.all.len()), grid.column(n).last())).collect::<Vec<_>>();
        let within = |steps: &[f32], most: f32| steps.iter().filter(|s| **s < most).count();
        let on = |steps: &[f32]| if within(steps, NEXT_ROW) > 1 { within(steps, NEXT_ROW) } else { within(steps, NEXT) };
        on(&above).max(on(&below))
    }
}

/// Do two cells or more of one band start or end where those of the other do?
fn in_columns(a: &Band, b: &Band) -> bool {
    let same = |a: f32, b: f32, height: f32| (a - b).abs() < height * EDGE;
    a.iter().filter(|(_, a)| b.iter().any(|(_, b)| same(a.left, b.left, a.height()) || same(a.right, b.right, a.height()))).count() > 1
}

/// Is this a piece of a line that goes on after a space that can be one between words?
fn runs_on(band: &Band, at: usize) -> bool {
    let close = |a: usize, b: usize| {
        let (Some((_, a)), Some((_, b))) = (band.get(a), band.get(b)) else { return false };
        a.line == b.line && b.left - a.right < a.height() * SPACE * 2.0
    };
    at > 0 && close(at - 1, at) || close(at, at + 1)
}

/// Which columns something stands in.
fn touched<'a>(columns: &'a [[f32; 2]], cell: &'a Cell) -> impl Iterator<Item = usize> + 'a {
    columns.iter().enumerate().filter(|(_, [left, right])| cell.left < *right && *left < cell.right).map(|(n, _)| n)
}

/// Makes room for a cell. Columns with less than `gutter` between them become one.
fn add(columns: &mut Vec<[f32; 2]>, cell: &Cell, gutter: f32) {
    let mut new = [cell.left, cell.right];
    columns.retain(|c| {
        let apart = c[1] + gutter <= new[0] || new[1] + gutter <= c[0];
        if !apart {
            new = [c[0].min(new[0]), c[1].max(new[1])];
        }
        apart
    });
    columns.push(new);
    columns.sort_by(|a, b| a[0].total_cmp(&b[0]));
}

/// A cell in a block: its band, and its column (None: it goes over several).
struct Place {
    band: usize,
    column: Option<usize>,
    cell: Cell,
}

/// The cells of a block, each in its column. What stands side by side in one column is one cell.
struct Grid {
    places: Vec<Place>,
    /// The places in each column, from top to bottom.
    of_columns: Vec<Vec<usize>>,
    /// How many cells each band has.
    in_bands: Vec<usize>,
    /// All cells that are in it, by their numbers.
    numbers: Vec<usize>,
    /// How many times two became one that stood far apart.
    joined: usize,
    bands: usize,
    columns: usize,
}

impl Grid {
    fn of(block: &Block) -> Grid {
        let (mut places, mut numbers, mut joined) = (Vec::<Place>::new(), Vec::new(), 0);
        for (band, cells) in block.all[block.range.clone()].iter().enumerate() {
            for &(number, cell) in cells {
                let mut over = touched(&block.columns, cell);
                let Some(first) = over.next() else { continue };
                let column = over.next().is_none().then_some(first);
                numbers.push(number);
                match places.last_mut() {
                    Some(p) if p.band == band && p.column == column => {
                        joined += usize::from(cell.left - p.cell.right > cell.height() * SPACE * 2.0);
                        p.cell.join(&cell.text, cell.right);
                    }
                    _ => places.push(Place { band, column, cell: cell.clone() }),
                }
            }
        }
        let mut of_columns = vec![Vec::new(); block.columns.len()];
        let mut in_bands = vec![0; block.range.len()];
        for (n, p) in places.iter().enumerate() {
            p.column.into_iter().for_each(|column| of_columns[column].push(n));
            in_bands[p.band] += 1;
        }
        Grid { places, of_columns, in_bands, numbers, joined, bands: block.range.len(), columns: block.columns.len() }
    }

    fn column(&self, n: usize) -> impl DoubleEndedIterator<Item = &Place> {
        self.of_columns[n].iter().map(|&n| &self.places[n])
    }

    /// The cells of a column in some of the bands.
    fn within(&self, column: usize, bands: Range<usize>) -> impl Iterator<Item = &Place> {
        let all = &self.of_columns[column];
        let at = |band: usize| all.partition_point(|&n| self.places[n].band < band);
        all[at(bands.start)..at(bands.end)].iter().map(|&n| &self.places[n])
    }

    fn has(&self, column: usize, band: usize) -> bool {
        self.within(column, band..band + 1).next().is_some()
    }

    /// Does this band have something in another column too?
    fn shared(&self, place: &Place) -> bool {
        self.in_bands[place.band] > 1
    }

    /// The column that has one line in each row: what the others have besides goes on from there, or else most of
    /// its cells stand beside others, the furthest apart.
    fn key(&self) -> usize {
        let clear = |&key: &usize| {
            let mut longer = (0..self.columns).filter(|&n| self.column(n).any(|p| !self.has(key, p.band))).peekable();
            longer.peek().is_some() && longer.all(|n| !self.starts(n, key).is_empty())
        };
        if let Some(key) = (0..self.columns).find(clear) {
            return key;
        }
        let rank = |n: usize| (self.column(n).filter(|p| self.shared(p)).count(), median(&self.steps(n)));
        (0..self.columns).fold(0, |a, b| if rank(b).partial_cmp(&rank(a)) == Some(std::cmp::Ordering::Greater) { b } else { a })
    }

    /// The steps from one cell of a column to the next.
    fn steps(&self, column: usize) -> Vec<f32> {
        let middles: Vec<f32> = self.column(column).map(|p| p.cell.middle()).collect();
        middles.windows(2).map(|m| m[1] - m[0]).filter(|step| *step > 0.0).collect()
    }

    /// The bands where the text of each row starts, when the key column makes that clear: it stands beside the
    /// first line in each row, or beside the middle. Then the lines find their rows also when rows are hardly
    /// further apart than lines. (On a page with a list at its edge, lines beside the list start anywhere in
    /// a sentence.) Empty: it isn't clear, or each row has one line.
    fn starts(&self, column: usize, key: usize) -> Vec<usize> {
        let (lines, keys): (Vec<&Place>, Vec<&Place>) = (self.column(column).collect(), self.column(key).collect());
        if column == key || lines.len() <= keys.len() {
            return Vec::new();
        }
        let tops = || lines.iter().copied().filter(|l| self.has(key, l.band)).collect::<Vec<_>>();
        let starts = centred(&lines, &keys, least(&self.steps(column)) * LOOSE).unwrap_or_else(tops);
        if starts.len() * 10 < keys.len() * 9 {
            return Vec::new();
        }
        let inside = |p: &&Place| p.cell.text.starts_with(char::is_lowercase);
        let (at_start, all) = (starts.iter().copied().filter(inside).count(), lines.iter().copied().filter(inside).count());
        let clear = at_start * 3 <= starts.len() && (all - at_start) * 2 > lines.len() - starts.len();
        if clear { starts.iter().map(|p| p.band).collect() } else { Vec::new() }
    }

    /// The row of each cell of a column, where text can go over several lines: a row is named by its band in
    /// the key column. The second is how many cells or groups of lines stand in line with a row, of how many.
    fn in_rows(&self, column: usize, key: usize) -> (Vec<(&Place, usize)>, [usize; 2]) {
        let (line, row) = (least(&self.steps(column)), least(&self.steps(key)));
        let starts = self.starts(column, key);
        let together = if column != key && (line < row * WRAPPED || !starts.is_empty()) { line * LOOSE } else { 0.0 };
        let cells: Vec<&Place> = self.column(column).collect();
        let (mut rows, mut in_line, mut all) = (Vec::new(), 0, 0);
        for group in cells.chunk_by(|a, b| b.cell.middle() - a.cell.middle() < together && starts.binary_search(&b.band).is_err()) {
            all += 1;
            let (first, last) = (group[0], group[group.len() - 1]);
            let middle = (first.cell.middle() + last.cell.middle()) / 2.0;
            let mut within = self.within(key, first.band.saturating_sub(NEAR)..last.band + NEAR + 1).filter(|p| (first.cell.top..last.cell.bottom).contains(&p.cell.middle()));
            match (within.next(), within.next()) {
                (Some(p), None) if p.cell.level(middle, &first.cell) || p.cell.level(first.cell.middle(), &first.cell) => {
                    in_line += 1;
                    rows.extend(group.iter().map(|cell| (*cell, p.band)));
                }
                // (Nothing in the key column: a row of its own when something else stands beside it.)
                (None, _) => {
                    in_line += usize::from(self.shared(first));
                    rows.extend(group.iter().map(|p| (*p, first.band)));
                }
                _ => rows.extend(group.iter().map(|p| (*p, p.band))),
            }
        }
        (rows, [in_line, all])
    }

    /// A column that doesn't stand in line with the others.
    fn odd_column(&self) -> Option<usize> {
        let key = self.key();
        (0..self.columns).find(|&n| {
            let (_, [in_line, all]) = self.in_rows(n, key);
            (in_line as f32) < all as f32 * IN_LINE
        })
    }

    fn table(&self, goes_on: usize) -> Option<Table> {
        let key = self.key();
        let mut rows: Vec<Vec<String>> = vec![Vec::new(); self.bands];
        for column in 0..self.columns {
            for (place, row) in self.in_rows(column, key).0 {
                let row = &mut rows[row];
                row.resize(self.columns, String::new());
                if !row[column].is_empty() {
                    row[column].push(' ');
                }
                row[column] += &place.cell.text;
            }
        }
        let over = self.places.iter().filter(|p| p.column.is_none());
        let full: Vec<&Vec<String>> = rows.iter().filter(|r| !r.is_empty()).collect();
        // (One cell alone at an end is something else, or the block that ends before it is the table.)
        if [full.first(), full.last()].iter().flatten().any(|r| r.iter().filter(|t| !t.is_empty()).count() < 2) {
            return None;
        }
        // (A column that is cut in many rows isn't one column.)
        if goes_on > 1 || self.joined * 8 > self.places.len() || full.len() < LEAST_ROWS || !self.has_edges() || !self.has_gutters() || !self.reads_like_a_table(&full, goes_on) {
            return None;
        }
        let filled = full.iter().flat_map(|r| r.iter()).filter(|t| !t.is_empty()).count();
        let worth = (filled * 2).saturating_sub(full.len() * self.columns);
        for p in over {
            // (Beside other cells: the columns aren't what they seemed.)
            if !rows[p.band].is_empty() {
                return None;
            }
            rows[p.band] = vec![p.cell.text.clone()];
        }
        let rows = rows.iter().filter(|r| !r.is_empty()).map(|r| r.join("\t").trim_end().to_string()).collect();
        Some(Table { cells: self.numbers.clone(), rows, worth })
    }

    /// Does each column have an edge or a middle in common? Words that only happen to stand above each other don't.
    fn has_edges(&self) -> bool {
        (0..self.columns).all(|n| {
            let edges: [fn(&Cell) -> f32; 3] = [|c| c.left, |c| c.right, |c| (c.left + c.right) / 2.0];
            edges.iter().any(|edge| {
                let usual = median(&self.column(n).map(|p| edge(&p.cell)).collect::<Vec<_>>());
                let at = self.column(n).filter(|p| (edge(&p.cell) - usual).abs() < p.cell.height() * EDGE).count();
                at as f32 >= self.column(n).count() as f32 * AT_EDGE
            })
        })
    }

    /// Is there more than a wide space between the columns, at least in some rows?
    fn has_gutters(&self) -> bool {
        (1..self.columns).all(|n| {
            let pairs = || self.places.windows(2).filter(move |p| p[0].band == p[1].band && p[0].column == Some(n - 1) && p[1].column == Some(n));
            let wide = pairs().filter(|p| p[1].cell.left - p[0].cell.right > p[0].cell.height() * WIDE).count();
            wide * 2 >= pairs().count()
        })
    }

    /// Not text in columns, a list, or code.
    fn reads_like_a_table(&self, rows: &[&Vec<String>], goes_on: usize) -> bool {
        let column = |n: usize| rows.iter().map(move |r| r[n].as_str()).filter(|t| !t.is_empty());
        let all = || (0..self.columns).flat_map(column);
        let share = |n: usize, is: fn(&str) -> bool| column(n).filter(|t| is(t)).count() as f32 / column(n).count().max(1) as f32;
        // (By the lines of the picture, not by the joined ones.)
        let words = |n: usize| self.column(n).map(|p| words(&p.cell.text)).sum::<f32>() / self.column(n).count().max(1) as f32;
        if (0..self.columns).all(|n| words(n) >= SENTENCE) || (0..self.columns).any(|n| share(n, has_mark) >= 0.25) || share(0, |t| !t.contains(char::is_alphanumeric)) >= 0.5 {
            return false;
        }
        let inside = self.places.iter().filter(|p| p.cell.text.starts_with(char::is_lowercase)).count() as f32;
        if (0..self.columns).all(|n| words(n) >= NARROW) && inside >= self.places.len() as f32 * GOES_ON {
            return false;
        }
        // Sentences that go on beside nothing: a page with something at its edge.
        if goes_on > 0 && (0..self.columns).any(|n| words(n) >= SENTENCE) {
            return false;
        }
        let alone = |n: usize| rows.iter().filter(|r| !r[n].is_empty() && r.iter().filter(|t| !t.is_empty()).count() == 1).count();
        if (0..self.columns).any(|n| words(n) >= SENTENCE && alone(n) * 4 > rows.len()) {
            return false;
        }
        if all().filter(|t| is_code(t)).count() * 4 >= all().count() {
            return false;
        }
        // The marks or numbers of a list or of lines of code, from the first row on. (A table has a heading there,
        // or its numbers go up in other steps.)
        let listed = |n: usize| {
            let first = column(n).next().unwrap_or_default();
            let numbers: Vec<(usize, i64)> = rows.iter().enumerate().filter_map(|(at, r)| Some((at, number(&r[n])?))).collect();
            let next = numbers.windows(2).filter(|n| n[1].1.checked_sub(n[0].1) == Some((n[1].0 - n[0].0) as i64)).count();
            // (Some of them can be misread, and a round bullet is read as a letter.)
            is_mark(first) && share(n, is_mark) >= IN_LINE
                || ["o", "e"].contains(&first) && column(n).all(|t| t == first)
                || (number(first).is_some() || ["l", "I", "O", "S", "B"].contains(&first)) && numbers.len() * 4 >= column(n).count() * 3 && next * 5 >= (column(n).count() - 1) * 3
        };
        // With more columns it can still be a table, unless another column with text after it is numbered too: those
        // are two lists side by side, or code with two numbers for each line.
        let numbered = |n: usize| listed(n) && share(n + 1, |t| number(t).is_some()) < 0.5;
        if listed(0) && (self.columns == 2 || goes_on > 0 || (1..self.columns - 1).any(numbered)) {
            return false;
        }
        let numbers = (0..self.columns).any(|n| share(n, |t| t.contains(|c: char| c.is_ascii_digit())) >= 0.6);
        (numbers || goes_on == 0) && all().count() as f32 >= (rows.len() * self.columns) as f32 * if numbers { FILLED } else { FILLED_WORDS }
    }
}

/// The first line of each row, when each of these cells stands beside the middle of its lines. Lines that are
/// `apart` or further are in different rows.
fn centred<'a>(lines: &[&'a Place], keys: &[&Place], apart: f32) -> Option<Vec<&'a Place>> {
    let mut rest = lines;
    let mut starts = Vec::new();
    for key in keys {
        let first = rest.first()?;
        let last = rest.iter().position(|l| key.cell.level((first.cell.middle() + l.cell.middle()) / 2.0, &first.cell))?;
        if rest[..=last].windows(2).any(|l| l[1].cell.middle() - l[0].cell.middle() >= apart) {
            return None;
        }
        starts.push(*first);
        rest = &rest[last + 1..];
    }
    rest.is_empty().then_some(starts)
}

fn least(steps: &[f32]) -> f32 {
    steps.iter().copied().fold(f32::MAX, f32::min)
}

/// The value in the middle, 0 for none.
fn median(values: &[f32]) -> f32 {
    let mut values = values.to_vec();
    values.sort_by(f32::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

/// How many words, also where a language writes no spaces.
fn words(text: &str) -> f32 {
    let dense = text.chars().filter(|c| ('\u{3040}'..='\u{9fff}').contains(c)).count();
    text.split_whitespace().count() as f32 + dense as f32 / 2.0
}

/// The mark in front of an entry of a list.
fn has_mark(text: &str) -> bool {
    text.starts_with(['•', '◦', '▪', '●', '○', '·', '□', '☐', '☑', '✓', '✔']) || ["- ", "– ", "* "].iter().any(|m| text.starts_with(m))
}

/// What a list can have in place of a mark: "3.", "b)", "(iv)".
fn is_mark(text: &str) -> bool {
    let inside = text.trim_start_matches('(').trim_end_matches(['.', ')', ':']);
    inside.len() < text.len() && text.ends_with(['.', ')', ':']) && (inside.chars().count() == 1 || number(inside).is_some() || !inside.is_empty() && inside.chars().all(|c| "ivxIVX".contains(c)))
}

/// The last part of a number such as "7", "7." or "2.7". (Three parts are a version.)
fn number(text: &str) -> Option<i64> {
    let text = text.trim_start_matches('(').trim_end_matches(['.', ')', ':']);
    text.split('.').map(|part| part.parse().ok()).collect::<Option<Vec<i64>>>().filter(|parts| parts.len() < 3)?.last().copied()
}

fn is_code(text: &str) -> bool {
    let option = text.strip_prefix('-').is_some_and(|t| t.starts_with(|c: char| c == '-' || c.is_alphabetic()));
    let call = text.char_indices().any(|(at, c)| c == '(' && text[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
    call || option || text.ends_with(['{', '}', ';', '(', ',']) || text == "=" || text.starts_with("= ") || ["()", "::", "=>", "->", "→", "//", "</", "/>", " = ", "==", "&&", "||"].iter().any(|t| text.contains(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of text: where each starts, across and down, and what it says. A letter is 8 wide, a line 20 high.
    fn page(lines: &[(f32, f32, &str)]) -> Vec<Line> {
        let line = |&(left, top, text): &(f32, f32, &str)| {
            let place = |at: usize| left + text[..at].chars().count() as f32 * 8.0;
            let word = |w: &str| w.as_ptr() as usize - text.as_ptr() as usize;
            let words = text.split_whitespace().map(|w| Word { text: w.into(), left: place(word(w)), right: place(word(w) + w.len()) }).collect();
            Line { text: text.into(), words, top, bottom: top + 20.0 }
        };
        lines.iter().map(line).collect()
    }

    fn read(lines: &[(f32, f32, &str)]) -> String {
        rows(page(lines)).join("\n")
    }

    /// Nothing is found in this: each line stays, in the order it was given.
    fn stays(lines: &[(f32, f32, &str)]) {
        assert_eq!(read(lines), lines.iter().map(|l| l.2).collect::<Vec<_>>().join("\n"));
    }

    /// Empty cells keep their place, numbers may stand at the right, and what is around the table stays.
    #[test]
    fn rows_stay_together() {
        let text = [
            (0.0, 0.0, "Kept in the storehouse this winter"),
            (0.0, 50.0, "Item"), (100.0, 50.0, "Kept"), (200.0, 50.0, "Note"),
            (0.0, 80.0, "Rope"), (116.0, 80.0, "12"),
            (0.0, 110.0, "Nails"), (108.0, 110.0, "388"), (200.0, 110.0, "Rusty"),
            (200.0, 140.0, "Gone"), (0.0, 140.0, "Paper"),
            (0.0, 200.0, "The next count follows in spring, when the boats are back."),
        ];
        let table = "Kept in the storehouse this winter\nItem\tKept\tNote\nRope\t12\nNails\t388\tRusty\nPaper\t\tGone\nThe next count follows in spring, when the boats are back.";
        assert_eq!(read(&text), table);
        // A reader can also give a column after the other, or a row as one line.
        let mut columns = text;
        columns[1..11].sort_by(|a, b| (a.0 as i32 / 100).cmp(&(b.0 as i32 / 100)).then(a.1.total_cmp(&b.1)));
        assert_eq!(read(&columns), table);
        assert_eq!(read(&[(0.0, 0.0, "Rope         12    Rusty"), (0.0, 30.0, "Nails       388    Good"), (0.0, 60.0, "Paper         1    Gone")]), "Rope\t12\tRusty\nNails\t388\tGood\nPaper\t1\tGone");
    }

    /// Under a table a sentence with a wider space, just where a column starts, is no row of it.
    #[test]
    fn a_sentence_below_is_no_row() {
        let mut lines = page(&[(0.0, 0.0, "Rope"), (100.0, 0.0, "for the boats"), (300.0, 0.0, "12"), (0.0, 30.0, "Nails"), (100.0, 30.0, "for the roof"), (300.0, 30.0, "388"), (0.0, 60.0, "Paper"), (100.0, 60.0, "for the long letters"), (300.0, 60.0, "7")]);
        let word = |text: &str, left: f32| Word { text: text.into(), left, right: left + text.len() as f32 * 8.0 };
        let words = vec![word("Counts", 36.0), word("were", 100.0), word("made", 140.0), word("on", 180.0), word("the", 204.0), word("last", 236.0), word("day", 276.0)];
        lines.push(Line { text: "Counts were made on the last day".into(), words, top: 90.0, bottom: 110.0 });
        assert_eq!(rows(lines).join("\n"), "Rope\tfor the boats\t12\nNails\tfor the roof\t388\nPaper\tfor the long letters\t7\nCounts were made on the last day");
    }

    /// A number in front of each row makes no list of it when there is more, or a heading above.
    #[test]
    fn rows_can_have_numbers() {
        assert_eq!(read(&[(0.0, 0.0, "1."), (60.0, 0.0, "Rope"), (200.0, 0.0, "31"), (0.0, 22.0, "2."), (60.0, 22.0, "Nails"), (200.0, 22.0, "28"), (0.0, 44.0, "3."), (60.0, 44.0, "Paper"), (200.0, 44.0, "7")]), "1.\tRope\t31\n2.\tNails\t28\n3.\tPaper\t7");
        assert_eq!(read(&[(0.0, 0.0, "Nr"), (60.0, 0.0, "Item"), (0.0, 22.0, "1"), (60.0, 22.0, "Rope"), (0.0, 44.0, "2"), (60.0, 44.0, "Nails"), (0.0, 66.0, "3"), (60.0, 66.0, "Paper")]), "Nr\tItem\n1\tRope\n2\tNails\n3\tPaper");
        let table = |rows: &[&str]| {
            let cells = rows.iter().enumerate().flat_map(|(n, row)| row.split('\t').enumerate().map(move |(c, t)| (c as f32 * 100.0, n as f32 * 22.0, t)));
            assert_eq!(read(&cells.collect::<Vec<_>>()), rows.join("\n"));
        };
        table(&["x\ty", "1\t1", "2\t4", "3\t9", "4\t16"]);
        table(&["Team\tW\tD\tL", "Rope\t1\t3\t5", "Nails\t2\t4\t6", "Oil\t3\t5\t7", "Tar\t4\t6\t8"]);
        table(&["2018\t310", "2020\t288", "2022\t207", "2024\t100"]);
        table(&["Rope\tx\tx", "Nails\tx\tx", "Oil\tx\tx"]);
        table(&["1\tRope\t10\t11", "2\tNails\t9\t12", "3\tOil\t7\t13"]);
        table(&["1.0.1\tRope", "1.0.2\tNails", "1.0.3\tPaper"]);
    }

    /// Text over several lines is one cell: beside its first line, or beside its middle.
    #[test]
    fn a_cell_can_have_several_lines() {
        let rows = "Item\tWhat it is for\tKept\nRope\tFor the boats that leave in spring\t12\nNails\tFor the roof\t388\nPaper\tFor letters and for maps of the harbour\t7";
        let text = |first: f32, last: f32| {
            [
                (0.0, -40.0, "Item"), (100.0, -40.0, "What it is for"), (300.0, -40.0, "Kept"),
                (0.0, first, "Rope"), (100.0, 0.0, "For the boats"), (300.0, first, "12"), (100.0, 22.0, "that leave in"), (100.0, 44.0, "spring"),
                (0.0, 76.0, "Nails"), (100.0, 76.0, "For the roof"), (300.0, 76.0, "388"),
                (0.0, last, "Paper"), (100.0, 108.0, "For letters and for"), (300.0, last, "7"), (100.0, 130.0, "maps of the harbour"),
            ]
        };
        assert_eq!(read(&text(0.0, 108.0)), rows);
        assert_eq!(read(&text(22.0, 119.0)), rows);
        // The lines of two rows never make one cell, wherever their middle is.
        let text = [
            (0.0, 0.0, "Nails"), (90.0, 0.0, "Tar"), (330.0, 0.0, "265"), (0.0, 42.0, "Lamp"), (90.0, 42.0, "Tar for in"), (330.0, 42.0, "408"),
            (0.0, 84.0, "Nails"), (90.0, 84.0, "Boat that has"), (330.0, 84.0, "462"), (90.0, 106.0, "and in for"),
            (0.0, 148.0, "Oil"), (90.0, 148.0, "Rope for the"), (330.0, 148.0, "655"), (90.0, 170.0, "that the spring"), (90.0, 192.0, "old the leave"),
        ];
        assert_eq!(read(&text), "Nails\tTar\t265\nLamp\tTar for in\t408\nNails\tBoat that has and in for\t462\nOil\tRope for the that the spring old the leave\t655");
        // The first row can have them too, with nothing above it.
        let text = [
            (200.0, -11.0, "Kept in the"), (0.0, 0.0, "Rope"), (100.0, 0.0, "12"), (200.0, 11.0, "old house"),
            (0.0, 44.0, "Nails"), (100.0, 44.0, "388"), (200.0, 44.0, "Roof"), (0.0, 77.0, "Paper"), (100.0, 77.0, "7"), (200.0, 77.0, "Desk"),
        ];
        assert_eq!(read(&text), "Rope\t12\tKept in the old house\nNails\t388\tRoof\nPaper\t7\tDesk");
        let text = [
            (100.0, 0.0, "Kept in the"), (250.0, 11.0, "Bought by"), (0.0, 22.0, "Rope"), (100.0, 22.0, "old house"), (400.0, 22.0, "12"), (250.0, 33.0, "the crew"), (100.0, 44.0, "by the sea"),
            (0.0, 74.0, "Nails"), (100.0, 74.0, "Roof"), (250.0, 74.0, "Oil"), (400.0, 74.0, "388"), (0.0, 104.0, "Paper"), (100.0, 104.0, "Desk"), (250.0, 104.0, "Tar"), (400.0, 104.0, "7"),
        ];
        assert_eq!(read(&text), "Rope\tKept in the old house by the sea\tBought by the crew\t12\nNails\tRoof\tOil\t388\nPaper\tDesk\tTar\t7");
    }

    /// A list at the edge of a window has rows of its own height.
    #[test]
    fn a_list_beside_a_table_stays_out() {
        let mut lines: Vec<(f32, f32, &str)> = ["Home", "Pictures", "Music", "Films", "Letters"].iter().enumerate().map(|(n, t)| (0.0, n as f32 * 37.0, *t)).collect();
        let table = [["one.png", "12 KB"], ["two.png", "9 KB"], ["three.png", "140 KB"], ["four.png", "3 KB"], ["five.png", "77 KB"], ["six.png", "5 KB"]];
        for (n, [name, size]) in table.iter().enumerate() {
            lines.extend([(200.0, n as f32 * 28.0, *name), (400.0, n as f32 * 28.0, *size)]);
        }
        assert_eq!(read(&lines), format!("Home\nPictures\nMusic\nFilms\nLetters\n{}", table.map(|r| r.join("\t")).join("\n")));
    }

    #[test]
    fn other_text_stays_as_it_is() {
        // Two columns of a page, whose lines stand side by side.
        stays(&[
            (0.0, 0.0, "The boats lie in shallow"), (300.0, 0.0, "came back before the snow."), (0.0, 22.0, "water, and light sand shows"), (300.0, 22.0, "Nobody had asked for the"),
            (0.0, 44.0, "through. A dry river stops"), (300.0, 44.0, "bill, which was 12.50 in"), (0.0, 66.0, "them in the north, and two"), (300.0, 66.0, "total. In spring the rest"),
        ]);
        // Narrow ones.
        stays(&[
            (0.0, 0.0, "The boats"), (120.0, 0.0, "came back"), (240.0, 0.0, "with letters"), (0.0, 22.0, "lie in the"), (120.0, 22.0, "before the"), (240.0, 22.0, "and maps"),
            (0.0, 44.0, "harbour, and"), (120.0, 44.0, "snow fell."), (240.0, 44.0, "that show"), (0.0, 66.0, "some of them"), (120.0, 66.0, "They had"), (240.0, 66.0, "the coast."),
        ]);
        // Lines of code with their numbers, and code in columns.
        stays(&[(0.0, 0.0, "7"), (60.0, 0.0, "import light"), (0.0, 22.0, "8"), (60.0, 22.0, "size is 12"), (0.0, 44.0, "9"), (60.0, 44.0, "left is size"), (0.0, 66.0, "10"), (60.0, 66.0, "done")]);
        for numbers in [["1", "2", "B", "4", "5"], ["l", "2", "3", "4", "5"]] {
            let texts = ["import os", "import re", "import sys", "size is 1", "done"];
            stays(&(0..5).flat_map(|n| [(0.0, n as f32 * 22.0, numbers[n]), (60.0, n as f32 * 22.0, texts[n])]).collect::<Vec<_>>());
        }
        stays(&[(0.0, 0.0, "wide(12);"), (200.0, 0.0, "// Lamps"), (0.0, 22.0, "high(7);"), (200.0, 22.0, "// Boats"), (0.0, 44.0, "deep(640);"), (200.0, 44.0, "// Ropes")]);
        // Lists with marks, numbers or neither.
        stays(&[(0.0, 0.0, "• Rope"), (200.0, 0.0, "• Milk"), (0.0, 22.0, "• Nails"), (200.0, 22.0, "• Bread"), (0.0, 44.0, "• Paper"), (200.0, 44.0, "• Oil")]);
        stays(&[(0.0, 0.0, "1."), (60.0, 0.0, "Open the door"), (0.0, 22.0, "2."), (60.0, 22.0, "Light the lamp"), (0.0, 44.0, "3."), (60.0, 44.0, "Read")]);
        for marks in [["a)", "b)", "c)"], ["(1)", "(2)", "(3)"], ["1.1", "1.2", "1.3"], ["i.", "ii.", "iii."], ["1.", "1.", "1."], ["3.", "2.", "1."], ["o", "o", "o"]] {
            stays(&[(0.0, 0.0, marks[0]), (60.0, 0.0, "Rope"), (0.0, 22.0, marks[1]), (60.0, 22.0, "Nails"), (0.0, 44.0, marks[2]), (60.0, 44.0, "Paper")]);
        }
        stays(&[(0.0, 0.0, "1."), (60.0, 0.0, "Rope"), (200.0, 0.0, "4."), (260.0, 0.0, "Milk"), (0.0, 22.0, "2."), (60.0, 22.0, "Nails"), (200.0, 22.0, "5."), (260.0, 22.0, "Bread"), (0.0, 44.0, "3."), (60.0, 44.0, "Paper"), (200.0, 44.0, "6."), (260.0, 44.0, "Oil")]);
        stays(&[(0.0, 0.0, "Rope"), (200.0, 0.0, "Milk"), (0.0, 22.0, "Nails"), (200.0, 22.0, "Bread"), (0.0, 44.0, "Paper"), (200.0, 44.0, "Oil"), (0.0, 66.0, "Lamps"), (0.0, 88.0, "Boats")]);
        // Words that stand beside each other by chance, and too few rows.
        stays(&[(0.0, 0.0, "Harbour"), (100.0, 0.0, "Oil"), (0.0, 30.0, "Sea"), (120.0, 30.0, "Lamps"), (30.0, 60.0, "Oil"), (150.0, 60.0, "Rope")]);
        stays(&[(0.0, 0.0, "Rope"), (200.0, 0.0, "12"), (0.0, 30.0, "Nails"), (200.0, 30.0, "388")]);
        assert!(rows(Vec::new()).is_empty());
    }

    /// Without places a line is in no table, and the ones around it don't need it.
    #[test]
    fn a_line_without_places_stays() {
        let mut lines = page(&[(0.0, 0.0, "Rope"), (200.0, 0.0, "12"), (0.0, 30.0, "Nails"), (200.0, 30.0, "388"), (0.0, 60.0, "Paper"), (200.0, 60.0, "7")]);
        lines.insert(2, Line { text: "on its side".into(), words: Vec::new(), top: 0.0, bottom: 90.0 });
        assert_eq!(rows(lines), ["Rope\t12", "Nails\t388", "Paper\t7", "on its side"]);
    }

    /// A table as long as the longest capture is found, and as many short words are no table. The search stops at its limits.
    #[test]
    fn a_long_capture_is_read_too() {
        let names: Vec<(String, String)> = (0..1000).map(|n| (format!("Boat {}", n * 7), format!("{}", n * 13))).collect();
        let lines: Vec<(f32, f32, &str)> = names.iter().enumerate().flat_map(|(n, (a, b))| [(0.0, n as f32 * 30.0, a.as_str()), (200.0, n as f32 * 30.0, b.as_str())]).collect();
        assert_eq!(read(&lines), names.iter().map(|(a, b)| format!("{a}\t{b}")).collect::<Vec<_>>().join("\n"));
        let links: Vec<(f32, f32, &str)> = (0..1197).flat_map(|n| (0..4).filter(move |c| n % 7 < 6 - c).map(move |c| (c as f32 * 150.0, (n + n / 7) as f32 * 25.0, ["Rope", "Nails", "Paper", "Oil"][c]))).collect();
        stays(&links);
        // It looks at no more than it may.
        let cells = cells(&page(&lines));
        for (cells_left, bands_left, found) in [(MOST, MOST_BANDS, 1), (lines.len() - 1, MOST_BANDS, 0), (MOST, lines.len() / 2 - 1, 0)] {
            let mut tables = Vec::new();
            find(&bands(&cells), &mut tables, &mut Left { cells: cells_left, bands: bands_left });
            assert_eq!(tables.iter().filter(|t| t.rows.len() == names.len()).count(), found);
        }
    }

    /// The places of the ink differ with the letters, those of the line don't.
    #[test]
    fn lines_of_ink_have_one_height() {
        // At size 100, with the feet of the letters at 200.
        let line = |text: &str, over: f32, under: f32| {
            let l = Line::from_ink(text.into(), Vec::new(), 200.0 - over, 200.0 + under);
            [l.top, l.bottom].map(f32::round)
        };
        for (text, over, under) in [("Egg", 72.0, 21.0), ("arc", 53.0, 0.0), ("page", 53.0, 21.0), ("Boat 12", 72.0, 0.0), ("a-c", 53.0, 0.0)] {
            assert_eq!(line(text, over, under), [99.0, 229.0], "{text}");
        }
        assert_eq!(line("-", 30.0, -24.0), [170.0, 176.0]);
    }
}
