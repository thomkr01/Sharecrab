//! Reading a SQLite database file in plain Rust: read only, no SQL, just tables and their rows.
//! Enough to bring ShareX's History.db over without SQLite's C code. Follows the file format
//! (sqlite.org/fileformat.html): the header, table b-trees (inner and leaf pages), cells that
//! spill onto overflow pages, and records with their typed values. Everything is bounds-checked:
//! a damaged file gives an error, never a crash.

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    /// The value as text (numbers written out, nothing for NULL).
    pub fn text(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Int(i) => i.to_string(),
            Value::Real(r) => r.to_string(),
            Value::Text(t) => t.clone(),
            Value::Blob(b) => String::from_utf8_lossy(b).into_owned(),
        }
    }
}

/// A table: its name, first page and column names (with which one is the row id, if any).
#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub root: u32,
    pub columns: Vec<String>,
    /// The `INTEGER PRIMARY KEY` column, stored as the row id.
    pub rowid_column: Option<usize>,
    /// Columns of decimal type (REAL, FLOAT, DOUBLE): SQLite stores whole numbers there as
    /// integers and reads them back as decimals.
    pub real: Vec<bool>,
}

pub struct Db<'a> {
    b: &'a [u8],
    page_size: usize,
    usable: usize,
    /// None = UTF-8; Some(false) = UTF-16 little-endian; Some(true) = big-endian.
    utf16: Option<bool>,
}

type R<T> = Result<T, String>;

fn bad(what: &str) -> String {
    format!("the database file is damaged ({what})")
}

/// A variable-length number: (value, bytes used).
fn varint(b: &[u8]) -> R<(i64, usize)> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let x = *b.get(i).ok_or_else(|| bad("short number"))?;
        if i == 8 {
            v = (v << 8) | x as u64;
            return Ok((v as i64, 9));
        }
        v = (v << 7) | (x & 0x7F) as u64;
        if x & 0x80 == 0 {
            return Ok((v as i64, i + 1));
        }
    }
    Err(bad("number"))
}

impl<'a> Db<'a> {
    pub fn open(b: &'a [u8]) -> R<Db<'a>> {
        if b.len() < 100 || &b[..16] != b"SQLite format 3\0" {
            return Err("not a SQLite database".into());
        }
        let ps = u16::from_be_bytes([b[16], b[17]]) as usize;
        let page_size = if ps == 1 { 65_536 } else { ps };
        if !(512..=65_536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(bad("page size"));
        }
        let usable = page_size - b[20] as usize;
        if usable < 480 {
            return Err(bad("usable size"));
        }
        let utf16 = match u32::from_be_bytes([b[56], b[57], b[58], b[59]]) {
            0 | 1 => None,
            2 => Some(false),
            3 => Some(true),
            _ => return Err(bad("text encoding")),
        };
        Ok(Db { b, page_size, usable, utf16 })
    }

    fn page(&self, n: u32) -> R<&'a [u8]> {
        let start = (n as usize).checked_sub(1).ok_or_else(|| bad("page 0"))? * self.page_size;
        self.b.get(start..start + self.page_size).ok_or_else(|| bad("page past the end"))
    }

    /// Every table, from the schema on page 1.
    pub fn tables(&self) -> R<Vec<Table>> {
        let mut out = Vec::new();
        for (_, row) in self.rows(1)? {
            let get = |i: usize| row.get(i).cloned().unwrap_or(Value::Null);
            if get(0).text() != "table" {
                continue;
            }
            let root = match get(3) {
                Value::Int(r) if r > 0 => r as u32,
                _ => continue,
            };
            let (columns, rowid_column, real) = columns_of(&get(4).text());
            out.push(Table { name: get(1).text(), root, columns, rowid_column, real });
        }
        Ok(out)
    }

    pub fn table(&self, name: &str) -> R<Table> {
        self.tables()?.into_iter().find(|t| t.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no table named {name}"))
    }

    /// A table's rows in row-id order, each with its values (the row id filled into its
    /// INTEGER PRIMARY KEY column). One from before a column was added is shorter: that column is NULL.
    pub fn read(&self, t: &Table) -> R<Vec<Vec<Value>>> {
        Ok(self
            .rows(t.root)?
            .into_iter()
            .map(|(rowid, mut v)| {
                for (x, real) in v.iter_mut().zip(&t.real) {
                    if let (true, Value::Int(i)) = (*real, &*x) {
                        *x = Value::Real(*i as f64);
                    }
                }
                if let Some(x) = t.rowid_column.and_then(|i| v.get_mut(i)).filter(|x| **x == Value::Null) {
                    *x = Value::Int(rowid);
                }
                v
            })
            .collect())
    }

    /// (row id, values) of every row in the table b-tree starting at `root`.
    fn rows(&self, root: u32) -> R<Vec<(i64, Vec<Value>)>> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![(root, 0usize)];
        // (All rows together aren't larger than their file. Without that, a page that goes on in itself, or many
        // cells that name one row, would fill all memory.)
        let mut left = self.b.len();
        // Depth first, children left to right: rows come out in row-id order.
        while let Some((n, depth)) = stack.pop() {
            if depth > 64 || !seen.insert(n) {
                return Err(bad("pages loop"));
            }
            let p = self.page(n)?;
            let h = if n == 1 { 100 } else { 0 };
            let kind = *p.get(h).ok_or_else(|| bad("page header"))?;
            let cells = u16::from_be_bytes([p[h + 3], p[h + 4]]) as usize;
            let head = if kind == 0x05 { 12 } else { 8 };
            let ptr = |i: usize| -> R<usize> {
                let at = h + head + i * 2;
                let b = p.get(at..at + 2).ok_or_else(|| bad("cell list"))?;
                Ok(u16::from_be_bytes([b[0], b[1]]) as usize)
            };
            match kind {
                0x05 => {
                    let right = u32::from_be_bytes(p[h + 8..h + 12].try_into().map_err(|_| bad("page header"))?);
                    let mut kids = Vec::with_capacity(cells + 1);
                    for i in 0..cells {
                        let c = ptr(i)?;
                        let b = p.get(c..c + 4).ok_or_else(|| bad("inner cell"))?;
                        kids.push(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
                    }
                    kids.push(right);
                    for k in kids.into_iter().rev() {
                        stack.push((k, depth + 1));
                    }
                }
                0x0D => {
                    for i in 0..cells {
                        let c = ptr(i)?;
                        let cell = p.get(c..).ok_or_else(|| bad("cell"))?;
                        let (size, a) = varint(cell)?;
                        let (rowid, b2) = varint(&cell[a..])?;
                        left = left.checked_sub(size as usize).ok_or_else(|| bad("cell"))?;
                        let payload = self.payload(&cell[a + b2..], size as usize)?;
                        out.push((rowid, self.record(&payload)?));
                    }
                }
                _ => return Err(bad("unknown page kind")),
            }
        }
        Ok(out)
    }

    /// A cell's whole payload, following overflow pages when it doesn't fit.
    fn payload(&self, local: &[u8], size: usize) -> R<Vec<u8>> {
        let u = self.usable;
        let x = u - 35;
        if size <= x {
            return Ok(local.get(..size).ok_or_else(|| bad("cell"))?.to_vec());
        }
        let m = ((u - 12) * 32 / 255) - 23;
        let k = m + ((size - m) % (u - 4));
        let here = if k <= x { k } else { m };
        let mut out = local.get(..here).ok_or_else(|| bad("cell"))?.to_vec();
        let mut next = u32::from_be_bytes(local.get(here..here + 4).ok_or_else(|| bad("overflow"))?.try_into().map_err(|_| bad("overflow"))?);
        let mut hops = 0;
        while out.len() < size {
            hops += 1;
            if next == 0 || hops > 1_000_000 {
                return Err(bad("overflow chain"));
            }
            let p = self.page(next)?;
            next = u32::from_be_bytes([p[0], p[1], p[2], p[3]]);
            let take = (size - out.len()).min(u - 4);
            out.extend_from_slice(&p[4..4 + take]);
        }
        Ok(out)
    }

    fn record(&self, r: &[u8]) -> R<Vec<Value>> {
        let (hsize, mut at) = varint(r)?;
        let hsize = hsize as usize;
        let mut types = Vec::new();
        while at < hsize {
            let (t, n) = varint(r.get(at..).ok_or_else(|| bad("record"))?)?;
            types.push(t);
            at += n;
        }
        let mut body = hsize;
        let mut out = Vec::with_capacity(types.len());
        for t in types {
            let take = |len: usize, body: &mut usize| -> R<&[u8]> {
                let s = r.get(*body..*body + len).ok_or_else(|| bad("record value"))?;
                *body += len;
                Ok(s)
            };
            let int = |s: &[u8]| s.iter().fold(if s.first().is_some_and(|b| b & 0x80 != 0) { -1i64 } else { 0 }, |a, b| (a << 8) | *b as i64);
            out.push(match t {
                0 => Value::Null,
                1..=4 => Value::Int(int(take(t as usize, &mut body)?)),
                5 => Value::Int(int(take(6, &mut body)?)),
                6 => Value::Int(int(take(8, &mut body)?)),
                7 => Value::Real(f64::from_bits(u64::from_be_bytes(take(8, &mut body)?.try_into().map_err(|_| bad("number"))?))),
                8 => Value::Int(0),
                9 => Value::Int(1),
                n if n >= 12 && n % 2 == 0 => Value::Blob(take(((n - 12) / 2) as usize, &mut body)?.to_vec()),
                n if n >= 13 => {
                    let s = take(((n - 13) / 2) as usize, &mut body)?;
                    Value::Text(match self.utf16 {
                        None => String::from_utf8_lossy(s).into_owned(),
                        Some(be) => {
                            let units: Vec<u16> = s.chunks_exact(2).map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
                            String::from_utf16_lossy(&units)
                        }
                    })
                }
                _ => return Err(bad("value type")),
            });
        }
        Ok(out)
    }
}

/// Column names from a CREATE TABLE statement, and which one is the row id.
fn columns_of(sql: &str) -> (Vec<String>, Option<usize>, Vec<bool>) {
    let (Some(a), Some(b)) = (sql.find('('), sql.rfind(')')) else { return (Vec::new(), None, Vec::new()) };
    let inner = sql.get(a + 1..b).unwrap_or_default();
    let mut parts = Vec::new();
    let (mut depth, mut start, mut quote) = (0, 0, None::<char>);
    for (i, ch) in inner.char_indices() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(ch),
            (None, '[') => quote = Some(']'),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    let mut cols = Vec::new();
    let mut rowid = None;
    let mut real = Vec::new();
    for p in parts {
        let p = p.trim();
        let up = p.to_ascii_uppercase();
        if ["PRIMARY ", "UNIQUE", "CHECK", "FOREIGN ", "CONSTRAINT "].iter().any(|k| up.starts_with(k)) {
            continue;
        }
        let name: String = match p.chars().next() {
            Some(q @ ('"' | '`' | '[')) => {
                let close = if q == '[' { ']' } else { q };
                p[1..].split(close).next().unwrap_or("").to_string()
            }
            _ => p.split_whitespace().next().unwrap_or("").to_string(),
        };
        let rest = up.split_whitespace().skip(1).collect::<Vec<_>>().join(" ");
        if rest.starts_with("INTEGER") && rest.contains("PRIMARY KEY") {
            rowid = Some(cols.len());
        }
        // The type is the words after the name: decimal affinity when it holds REAL, FLOA or DOUB
        // and none of INT, CHAR, CLOB, TEXT (SQLite's rules, in order).
        let ty = rest.split(|c: char| c == '(').next().unwrap_or("").split_whitespace().take_while(|w| !["PRIMARY", "NOT", "NULL", "DEFAULT", "UNIQUE", "CHECK", "REFERENCES", "COLLATE", "GENERATED", "CONSTRAINT"].contains(w)).collect::<Vec<_>>().join(" ");
        let text_like = ["INT", "CHAR", "CLOB", "TEXT"].iter().any(|k| ty.contains(k));
        real.push(!text_like && ["REAL", "FLOA", "DOUB"].iter().any(|k| ty.contains(k)));
        cols.push(name);
    }
    (cols, rowid, real)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Many cells of a page that are all the same large row.
    #[test]
    fn one_row_many_times_is_damage() {
        const PAGE: usize = 4096;
        let varint = |mut v: u64| {
            let mut out = vec![(v & 0x7F) as u8];
            while { v >>= 7; v > 0 } {
                out.insert(0, (v & 0x7F) as u8 | 0x80);
            }
            out
        };
        let here = (PAGE - 12) * 32 / 255 - 23;
        let (size, at) = ((here + (PAGE - 4) * 400) as u64, 3000usize);
        let mut b = vec![0u8; 512 * PAGE];
        b[..16].copy_from_slice(b"SQLite format 3\0");
        (b[16], b[100]) = (0x10, 0x0D);
        let cells = (at - 108) / 2;
        b[103..105].copy_from_slice(&(cells as u16).to_be_bytes());
        for i in 0..cells {
            b[108 + i * 2..110 + i * 2].copy_from_slice(&(at as u16).to_be_bytes());
        }
        let blob = varint(12 + 2 * (size - 5));
        let head = [varint(size), vec![1]].concat();
        let start = at + head.len();
        b[at..start].copy_from_slice(&head);
        b[start] = blob.len() as u8 + 1;
        b[start + 1..start + 1 + blob.len()].copy_from_slice(&blob);
        b[start + here..start + here + 4].copy_from_slice(&2u32.to_be_bytes());
        for page in 2..402u32 {
            let o = (page as usize - 1) * PAGE;
            b[o..o + 4].copy_from_slice(&(page + 1).to_be_bytes());
        }
        assert!(Db::open(&b).unwrap().tables().is_err());
    }

    #[test]
    fn a_table_with_its_brackets_the_wrong_way_has_no_columns() {
        assert_eq!(columns_of("CREATE TABLE a) b ("), columns_of("CREATE TABLE a ()"));
    }

    /// A row that says it is larger than the whole file, with a page that goes on in itself.
    #[test]
    fn a_row_larger_than_the_file_is_damage() {
        const PAGE: usize = 65_536;
        let varint = |mut v: u64| {
            let mut out = vec![(v & 0x7F) as u8];
            while { v >>= 7; v > 0 } {
                out.insert(0, (v & 0x7F) as u8 | 0x80);
            }
            out
        };
        let size = 100_000_000_000u64;
        let (u, m) = (PAGE as u64, (PAGE as u64 - 12) * 32 / 255 - 23);
        let k = m + (size - m) % (u - 4);
        let here = if k <= u - 35 { k } else { m } as usize;
        let mut b = vec![0u8; 2 * PAGE];
        b[..16].copy_from_slice(b"SQLite format 3\0");
        b[17] = 1; // pages of 65,536
        (b[100], b[104]) = (0x0D, 1); // a leaf with one cell
        b[108..110].copy_from_slice(&30_000u16.to_be_bytes());
        let head = [varint(size), varint(1)].concat();
        b[30_000..30_000 + head.len()].copy_from_slice(&head);
        let next = 30_000 + head.len() + here;
        b[next..next + 4].copy_from_slice(&2u32.to_be_bytes());
        b[PAGE..PAGE + 4].copy_from_slice(&2u32.to_be_bytes());
        assert!(Db::open(&b).unwrap().tables().is_err());
    }

    /// A database written by SQLite itself (the C library, in tests only): many rows over several
    /// pages, text too long for one page, a column added later, UTF-16 text. Read back in Rust,
    /// every value must match what SQLite reads.
    #[test]
    fn reads_what_sqlite_writes() {
        for enc in ["UTF-8", "UTF-16le", "UTF-16be"] {
            let path = std::env::temp_dir().join(format!("sharecrab-sqlite-{}.db", crate::naming::random_u64()));
            {
                let c = rusqlite::Connection::open(&path).unwrap();
                c.execute_batch(&format!("PRAGMA page_size=1024; PRAGMA encoding='{enc}';")).unwrap();
                c.execute_batch("CREATE TABLE \"History\" (Id INTEGER PRIMARY KEY AUTOINCREMENT, FilePath TEXT, DateTime TEXT, Type TEXT, Size REAL, Data BLOB);").unwrap();
                for i in 0..3000i64 {
                    let long = if i % 97 == 0 { "x\u{e9}\u{1F600}".repeat(900 + i as usize) } else { format!("C:\\Pictures\\shot {i} \u{f8}.png") };
                    c.execute("INSERT INTO History (FilePath, DateTime, Type, Size, Data) VALUES (?1, ?2, ?3, ?4, ?5)", rusqlite::params![long, format!("2026-11-{:02}T10:00:00", i % 28 + 1), if i % 3 == 0 { None } else { Some("Image") }, i as f64 * 1.5, vec![i as u8; (i % 7) as usize]]).unwrap();
                }
                c.execute_batch("ALTER TABLE History ADD COLUMN Tags TEXT; INSERT INTO History (FilePath, Tags) VALUES ('last', 'tag');").unwrap();
            }
            let bytes = std::fs::read(&path).unwrap();
            let db = Db::open(&bytes).unwrap();
            let t = db.table("history").unwrap();
            assert_eq!(t.columns, ["Id", "FilePath", "DateTime", "Type", "Size", "Data", "Tags"]);
            assert_eq!(t.rowid_column, Some(0));
            let mut ours = db.read(&t).unwrap();
            // (Not filled up: with thousands of columns, many short rows would take all memory.)
            assert_eq!((ours[0].len(), ours[3000].len()), (6, 7));
            ours.iter_mut().for_each(|row| row.resize(7, Value::Null));
            let c = rusqlite::Connection::open(&path).unwrap();
            let mut st = c.prepare("SELECT Id, FilePath, DateTime, Type, Size, Data, Tags FROM History ORDER BY Id").unwrap();
            let theirs: Vec<Vec<Value>> = st
                .query_map([], |r| {
                    Ok((0..7)
                        .map(|i| match r.get_ref(i).unwrap() {
                            rusqlite::types::ValueRef::Null => Value::Null,
                            rusqlite::types::ValueRef::Integer(v) => Value::Int(v),
                            rusqlite::types::ValueRef::Real(v) => Value::Real(v),
                            rusqlite::types::ValueRef::Text(t) => Value::Text(String::from_utf8_lossy(t).into_owned()),
                            rusqlite::types::ValueRef::Blob(b) => Value::Blob(b.to_vec()),
                        })
                        .collect())
                })
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            drop(st);
            drop(c);
            assert_eq!(ours.len(), 3001, "{enc}");
            for (i, (a, b)) in ours.iter().zip(&theirs).enumerate() {
                if a != b {
                    let short = |v: &Vec<Value>| v.iter().map(|x| match x { Value::Text(t) => format!("Text({} chars, starts {:?})", t.chars().count(), t.chars().take(12).collect::<String>()), o => format!("{o:?}") }).collect::<Vec<_>>();
                    panic!("{enc} row {i}: ours {:?} sqlite {:?}", short(a), short(b));
                }
            }
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn damaged_files_are_errors() {
        assert!(Db::open(b"hello").is_err());
        let mut b = b"SQLite format 3\0".to_vec();
        b.resize(4096, 0);
        b[16] = 0x10; // 4096
        b[100] = 0x0D;
        b[103] = 0xFF; // far too many cells
        b[104] = 0xFF;
        let db = Db::open(&b).unwrap();
        assert!(db.tables().is_err());
    }
}
