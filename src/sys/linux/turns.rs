//! Several encoders for one video, so that it gets all of the processor: each makes the pictures from one
//! key picture up to the next, which need no others. A second one starts only when the first falls behind.

use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

type Answer<T> = Result<T, String>;

const STOPPED: &str = "The video encoder stopped unexpectedly";

/// Makes a picture small: its pixels, its time in 100 ns, and whether it has to be a key picture. Gives its
/// data (none: it's the same picture as before) and whether it is one.
pub type Encode = Box<dyn FnMut(&[u8], i64, bool) -> Answer<(Vec<u8>, bool)>>;

/// Makes an encoder, in the thread that it stays in.
type Make = Arc<dyn Fn() -> Answer<Encode> + Send + Sync>;

/// A picture that is done.
pub struct Done {
    pub data: Vec<u8>,
    pub key: bool,
    pub time: i64,
}

/// Bytes of pictures that wait for the encoders at most (each encoder has some memory of its own as well).
/// A recording leaves pictures out rather than use more.
const MOST: usize = 512 << 20;

/// How much a video may take of the computer.
#[derive(Clone, Copy, PartialEq)]
pub enum Takes {
    /// All cores, and memory for pictures that wait.
    AsNeeded,
    /// One core, and three pictures at most: for what goes on all the time beside other work.
    Little,
}

/// Pictures an encoder is behind, about, before the next one takes over between two key pictures. Fewer would mean many more key
/// pictures, which are large.
const BEHIND: usize = 20;
/// Pictures an encoder that keeps up can have in hand.
const KEEPS_UP: usize = 2;

struct Worker {
    to: Sender<(Vec<u8>, i64, bool)>,
    from: Receiver<(Answer<(Vec<u8>, bool)>, Vec<u8>)>,
    /// Pictures it has to make yet.
    has: usize,
    /// Those it has made that wait for older ones of another.
    made: VecDeque<Answer<(Vec<u8>, bool)>>,
    /// Its own time: it sees its pictures right after each other, so its bitrate stays right.
    time: i64,
}

impl Worker {
    fn start(make: Make) -> Answer<Worker> {
        let (to, pictures) = channel::<(Vec<u8>, i64, bool)>();
        let (done, from) = channel();
        let (ready, made) = channel();
        // (A recording's, or that of the replay.)
        let code = crate::faults::of_this_thread();
        let work = move || {
            crate::faults::part_of(code);
            let mut encode = match make() {
                Ok(encode) => encode,
                Err(why) => return drop(ready.send(Err(why))),
            };
            let _ = ready.send(Ok(()));
            for (px, time, key) in pictures {
                let coded = encode(&px, time, key);
                if done.send((coded, px)).is_err() {
                    break;
                }
            }
        };
        std::thread::Builder::new().name("video-encoder".into()).spawn(work).map_err(|e| e.to_string())?;
        made.recv().unwrap_or_else(|_| Err(STOPPED.into()))?;
        Ok(Worker { to, from, has: 0, made: VecDeque::new(), time: 0 })
    }
}

pub struct Turns {
    make: Make,
    workers: Vec<Worker>,
    /// As many encoders at most.
    most: usize,
    /// As many pictures wait at most: in all, and for one encoder while another could take over.
    all: usize,
    each: usize,
    /// From one key picture to the next, and when the last one was (100 ns).
    period: i64,
    key_at: i64,
    /// Whose turn it is, and how many pictures it got since the last key picture.
    now: usize,
    turn: usize,
    /// Who got each picture that hasn't been given yet, and its time.
    order: VecDeque<(usize, i64)>,
    last: Option<i64>,
    /// Why no more can be made. The pictures before that are good.
    failed: Option<String>,
    /// Buffers to use again.
    spare: Vec<Vec<u8>>,
}

impl Turns {
    /// For pictures of `bytes` that come every `each` (100 ns), or not so often, with `keys` of them from one
    /// key picture to the next. `make` makes one more encoder.
    pub fn new(make: impl Fn() -> Answer<Encode> + Send + Sync + 'static, bytes: usize, each: i64, keys: usize, takes: Takes) -> Answer<Turns> {
        let (cores, room) = match takes {
            Takes::AsNeeded => (std::thread::available_parallelism().map_or(1, usize::from), MOST / bytes.max(1)),
            Takes::Little => (1, 0),
        };
        Turns::with(make, cores, room, each, keys)
    }

    fn with(make: impl Fn() -> Answer<Encode> + Send + Sync + 'static, cores: usize, room: usize, each: i64, keys: usize) -> Answer<Turns> {
        // While all have work, one is as far behind as it gets, one has just begun, and the others are in between.
        let most = cores.min(room * 2 / BEHIND).max(1);
        let all = room.min(keys * most / 2).max(KEEPS_UP + 1);
        let make: Make = Arc::new(make);
        let workers = vec![Worker::start(make.clone())?];
        // (Half a picture early, as times aren't even, and never after the encoder's own, which counts in the
        // same way: it would make two key pictures.)
        let period = each * keys as i64 - each / 2 - 20;
        Ok(Turns {
            make,
            workers,
            most,
            all,
            each: (all * 2 / most).max(KEEPS_UP + 1),
            period,
            key_at: 0,
            now: 0,
            turn: 0,
            order: VecDeque::new(),
            last: None,
            failed: None,
            spare: Vec::new(),
        })
    }

    /// A buffer for the next picture. What's in it doesn't matter.
    pub fn spare(&mut self) -> Vec<u8> {
        self.spare.pop().unwrap_or_default()
    }

    /// The next picture, and whether it has to be a key picture. Gives those that are done, in order. It waits
    /// while the encoders are too far behind.
    pub fn put(&mut self, px: Vec<u8>, time: i64, key: bool) -> Answer<Vec<Done>> {
        let mut done = self.done();
        while self.failed.is_none()
            && (self.workers.iter().map(|w| w.has).sum::<usize>() >= self.all || self.workers[self.now].has >= self.each && self.idle().is_none())
        {
            self.wait();
            done.extend(self.done());
        }
        if let Some(why) = &self.failed {
            // (The next call says it when there are pictures to give first.)
            return if done.is_empty() { Err(why.clone()) } else { Ok(done) };
        }
        let due = key || self.last.is_none() || time - self.key_at >= self.period;
        let behind = self.workers[self.now].has >= self.each && self.turn >= BEHIND / 2;
        let next = if due && self.workers[self.now].has > KEEPS_UP || behind { self.next() } else { None };
        self.now = next.unwrap_or(self.now);
        let begins = due || next.is_some();
        if begins {
            (self.turn, self.key_at) = (0, time);
        }
        self.turn += 1;
        let worker = &mut self.workers[self.now];
        worker.time += time - self.last.unwrap_or(time);
        self.last = Some(time);
        worker.has += 1;
        self.order.push_back((self.now, time));
        // (When it has ended, waiting for its pictures says so.)
        let _ = worker.to.send((px, worker.time, begins));
        Ok(done)
    }

    /// All that aren't done yet, and why some are missing, if any are.
    pub fn rest(&mut self) -> (Vec<Done>, Option<String>) {
        let mut done = self.done();
        while !self.order.is_empty() {
            self.wait();
            done.extend(self.done());
        }
        (done, self.failed.clone())
    }

    /// The encoder that takes over: one without work, or a new one.
    fn next(&mut self) -> Option<usize> {
        let next = self.idle()?;
        if next == self.workers.len() {
            match Worker::start(self.make.clone()) {
                Ok(worker) => self.workers.push(worker),
                Err(_) => {
                    // The system has no room for one more: those that run go on.
                    self.most = self.workers.len();
                    return None;
                }
            }
        }
        Some(next)
    }

    /// An encoder without work, or the place of one more.
    fn idle(&self) -> Option<usize> {
        self.workers.iter().position(|w| w.has == 0).or((self.workers.len() < self.most).then_some(self.workers.len()))
    }

    /// Takes back what one encoder has made.
    fn take(&mut self, who: usize, (coded, px): (Answer<(Vec<u8>, bool)>, Vec<u8>)) {
        self.workers[who].has -= 1;
        self.workers[who].made.push_back(coded);
        // (As many as a video needs that isn't behind.)
        if self.spare.len() <= KEEPS_UP {
            self.spare.push(px);
        }
    }

    /// The pictures that are done now, as far as no older one is missing.
    fn done(&mut self) -> Vec<Done> {
        for who in 0..self.workers.len() {
            while let Ok(made) = self.workers[who].from.try_recv() {
                self.take(who, made);
            }
        }
        let mut done = Vec::new();
        while let Some(&(who, time)) = self.order.front() {
            match self.workers[who].made.pop_front() {
                None => break,
                Some(Ok((data, key))) => {
                    self.order.pop_front();
                    done.push(Done { data, key, time });
                }
                Some(Err(why)) => self.fail(why),
            }
        }
        done
    }

    /// Waits for the oldest picture that isn't done.
    fn wait(&mut self) {
        let Some(&(who, _)) = self.order.front() else { return };
        match self.workers[who].from.recv() {
            Ok(made) => self.take(who, made),
            Err(_) => self.fail(STOPPED.into()),
        }
    }

    /// Nothing after a picture that failed is of use: it needs that picture.
    fn fail(&mut self, why: String) {
        self.failed = Some(why);
        self.order.clear();
    }
}

#[cfg(test)]
mod tests {
    use crate::locks::Mutex;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::Barrier;
    use std::time::Duration;

    /// From one picture to the next.
    const EACH: i64 = 1000;

    /// Encoders that take this long for a picture. Each picture becomes its first byte.
    fn slow(ms: u64, started: Arc<AtomicUsize>) -> impl Fn() -> Answer<Encode> + Send + Sync {
        move || {
            started.fetch_add(1, SeqCst);
            let mut last = None;
            Ok(Box::new(move |px: &[u8], time, key| {
                assert!(last.is_some() || key, "an encoder begins with a key picture");
                assert!(last.is_none_or(|t| time == t + EACH), "its own time goes on evenly");
                last = Some(time);
                std::thread::sleep(Duration::from_millis(ms));
                Ok((px.to_vec(), key))
            }))
        }
    }

    /// `waits`: each picture is made before the next one comes.
    fn film(turns: &mut Turns, pictures: u8, waits: bool) -> Vec<(u8, i64, bool)> {
        let mut done = Vec::new();
        for i in 0..pictures {
            done.extend(turns.put(vec![i], i64::from(i) * EACH, false).unwrap());
            if waits {
                turns.wait();
            }
        }
        done.extend(turns.rest().0);
        done.into_iter().map(|d| (d.data[0], d.time, d.key)).collect()
    }

    #[test]
    fn pictures_come_back_in_order_and_faster() {
        let started = Arc::new(AtomicUsize::new(0));
        let mut turns = Turns::with(slow(5, started.clone()), 4, 60, EACH, 30).unwrap();
        let began = std::time::Instant::now();
        let done = film(&mut turns, 200, false);
        assert!(began.elapsed() < Duration::from_millis(200 * 5 * 2 / 3), "{:?}", began.elapsed());
        assert_eq!(done.iter().map(|d| d.0).collect::<Vec<_>>(), (0..200).collect::<Vec<_>>());
        assert!(done.iter().all(|d| d.1 == i64::from(d.0) * EACH));
        let keys: Vec<u8> = done.iter().filter(|d| d.2).map(|d| d.0).collect();
        assert!(keys[0] == 0 && keys.windows(2).all(|k| (10..=30).contains(&(k[1] - k[0]))), "{keys:?}");
        assert_eq!(started.load(SeqCst), 4);
    }

    #[test]
    fn one_encoder_that_keeps_up_stays_alone() {
        let started = Arc::new(AtomicUsize::new(0));
        let mut turns = Turns::with(slow(0, started.clone()), 4, 60, EACH, 30).unwrap();
        let done = film(&mut turns, 100, true);
        assert_eq!(done.iter().filter(|d| d.2).map(|d| d.0).collect::<Vec<_>>(), [0, 30, 60, 90]);
        assert_eq!(started.load(SeqCst), 1);
    }

    #[test]
    fn no_more_wait_than_there_is_room_for() {
        // (Every encoder stands still until the gate opens.)
        let (gate, given) = (Arc::new(Barrier::new(2)), Arc::new(AtomicUsize::new(0)));
        let closed = Arc::new(Mutex::new(()));
        let hold = closed.lock().unwrap();
        let film = std::thread::spawn({
            let (gate, given, closed) = (gate.clone(), given.clone(), closed.clone());
            move || {
                let make = move || {
                    let closed = closed.clone();
                    Ok(Box::new(move |px: &[u8], _, key| {
                        drop(closed.lock());
                        Ok((px.to_vec(), key))
                    }) as Encode)
                };
                let mut turns = Turns::with(make, 4, 40, EACH, 30).unwrap();
                gate.wait();
                let mut done = 0;
                for i in 0..100 {
                    done += turns.put(vec![i], i64::from(i), false).unwrap().len();
                    given.fetch_add(1, SeqCst);
                }
                done + turns.rest().0.len()
            }
        });
        gate.wait();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(given.load(SeqCst), 40);
        drop(hold);
        assert_eq!(film.join().unwrap(), 100);
    }

    #[test]
    fn what_a_failed_encoder_made_before_is_kept() {
        let make = || Ok(Box::new(|px: &[u8], _, key| if px[0] == 3 { Err("no".to_string()) } else { Ok((px.to_vec(), key)) }) as Encode);
        let mut turns = Turns::with(make, 1, 60, EACH, 30).unwrap();
        let mut made = Vec::new();
        for i in 0..10 {
            match turns.put(vec![i], i64::from(i) * EACH, false) {
                Ok(done) => made.extend(done),
                Err(why) => assert_eq!(why, "no"),
            }
        }
        let (rest, why) = turns.rest();
        made.extend(rest);
        assert_eq!(made.iter().map(|d| d.data[0]).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(why.as_deref(), Some("no"));
        assert!(turns.put(vec![10], 0, false).is_err());
    }

    #[test]
    fn a_video_goes_on_when_no_more_encoders_start() {
        let started = AtomicUsize::new(0);
        let make = move || {
            let encode = |px: &[u8], _, key| {
                std::thread::sleep(Duration::from_millis(1));
                Ok((px.to_vec(), key))
            };
            if started.fetch_add(1, SeqCst) == 0 { Ok(Box::new(encode) as Encode) } else { Err("no room".into()) }
        };
        let mut turns = Turns::with(make, 4, 60, EACH, 30).unwrap();
        assert_eq!(film(&mut turns, 200, false).len(), 200);
        assert_eq!(turns.most, 1);
    }
}
