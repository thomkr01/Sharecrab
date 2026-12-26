//! Sound, in and out, in the way of PulseAudio. PipeWire speaks it too, so this
//! is one way for both. Each sound has a connection of its own: when that goes,
//! the server stops the sound.

use std::{
    collections::VecDeque,
    ffi::{CStr, CString},
    io::{BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use pulseaudio::protocol::{
    self, AuthParams, AuthReply, ChannelMap, Command, CommandReply, CorkStreamParams,
    CreatePlaybackStreamReply, CreateRecordStreamReply, Descriptor, DescriptorFlags, LatencyParams,
    PlaybackStreamParams, Prop, Props, RecordLatency, RecordStreamParams, SampleFormat, SampleSpec,
    ServerInfo, SetClientNameReply, SourceInfo, SubscriptionMask, TagStructReader,
    stream::{BufferAttr, StreamFlags},
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};

use crate::{Ear, Listen, Sensed};

/// The server answers at once. One that does not is broken.
const LONGEST_WAIT: Duration = Duration::from_secs(3);
/// The most that one message can hold.
const LARGEST: u32 = 64 << 20;
/// What the computer plays, on the speakers that are chosen now.
const PLAYED: &CStr = c"@DEFAULT_MONITOR@";

fn name(name: &str) -> Result<CString> {
    Ok(CString::new(name)?)
}

/// One message of the server.
enum Message {
    /// The answer to the question with this number. What it says is in `Server::body`.
    Answer(u32),
    /// The server refused what the question with this number asked for.
    Refused(u32, String),
    Told(Command),
    /// Sound, in `Server::body`.
    Sound,
}

struct Server {
    socket: BufReader<UnixStream>,
    version: u16,
    asked: u32,
    body: Vec<u8>,
    /// Where the answer begins in `body`.
    start: usize,
}

impl Server {
    fn new() -> Result<Self> {
        let path = pulseaudio::socket_path_from_env().context("no sound server is running")?;
        let socket = UnixStream::connect(path).context("no sound server is running")?;
        socket.set_read_timeout(Some(LONGEST_WAIT))?;
        socket.set_write_timeout(Some(LONGEST_WAIT))?;
        let cookie = pulseaudio::cookie_path_from_env().and_then(|path| std::fs::read(path).ok());
        // The server refuses another length. Where no program has made the file, it knows the person
        // by the socket, and takes any key.
        let mut cookie = cookie.unwrap_or_default();
        cookie.resize(256, 0);
        let mut server = Self {
            socket: BufReader::with_capacity(1 << 16, socket),
            version: protocol::MAX_VERSION,
            asked: 0,
            body: Vec::new(),
            start: 0,
        };
        let who = AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        };
        let theirs: AuthReply = server.ask(Command::Auth(who))?;
        server.version = protocol::MAX_VERSION.min(theirs.version);
        let mut props = Props::new();
        props.set(Prop::ApplicationName, c"Sharecrab");
        props.set(Prop::ApplicationIconName, name(crate::APP_ID)?);
        let _: SetClientNameReply = server.ask(Command::SetClientName(props))?;
        Ok(server)
    }

    /// Sends a question and gives its number.
    fn send(&mut self, command: &Command) -> Result<u32> {
        self.asked += 1;
        send(self.socket.get_mut(), self.asked, command, self.version)?;
        Ok(self.asked)
    }

    fn ask<T: CommandReply>(&mut self, command: Command) -> Result<T> {
        self.agreed(command)?;
        self.answer()
    }

    /// Asks, and waits until the server agrees. What else it says before that is not needed.
    fn agreed(&mut self, command: Command) -> Result<()> {
        let number = self.send(&command)?;
        loop {
            match self.next()? {
                Message::Answer(answered) if answered == number => return Ok(()),
                Message::Refused(answered, why) if answered == number => {
                    bail!("the sound server refused: {why}")
                }
                _ => {}
            }
        }
    }

    fn answer<T: CommandReply>(&self) -> Result<T> {
        let mut rest = self.body.get(self.start..).unwrap_or_default();
        Ok(TagStructReader::new(&mut rest, self.version).read()?)
    }

    /// Whether something came within this time.
    fn wait(&mut self, longest: Duration) -> Result<bool> {
        if !self.socket.buffer().is_empty() {
            return Ok(true);
        }
        let longest = Timespec::try_from(longest)?;
        let mut ready = [PollFd::from_borrowed_fd(
            self.socket.get_ref().as_fd(),
            PollFlags::IN,
        )];
        match poll(&mut ready, Some(&longest)) {
            Ok(count) => Ok(count > 0),
            Err(Errno::INTR) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn next(&mut self) -> Result<Message> {
        let head = protocol::read_descriptor(&mut self.socket).context("the sound server ended")?;
        if head.length > LARGEST {
            bail!("the sound server sent nonsense");
        }
        self.body.resize(head.length as usize, 0);
        self.socket.read_exact(&mut self.body)?;
        if head.channel != u32::MAX {
            return Ok(Message::Sound);
        }
        let mut rest = self.body.as_slice();
        let (number, command) = Command::read_tag_prefixed(&mut rest, self.version)?;
        self.start = self.body.len() - rest.fill_buf()?.len();
        Ok(match command {
            Command::Reply => Message::Answer(number),
            Command::Error(why) => Message::Refused(number, why.to_string()),
            command => Message::Told(command),
        })
    }
}

fn send(socket: &mut UnixStream, number: u32, command: &Command, version: u16) -> Result<()> {
    let mut bytes = Vec::new();
    protocol::encode_command_message(&mut bytes, number, command, version)?;
    Ok(socket.write_all(&bytes)?)
}

fn stereo(format: SampleFormat, rate: u32, channels: u8) -> (SampleSpec, ChannelMap) {
    let map = match channels {
        1 => ChannelMap::mono(),
        _ => ChannelMap::stereo(),
    };
    let spec = SampleSpec {
        format,
        channels,
        sample_rate: rate,
    };
    (spec, map)
}

/// The microphones by the names that the desktop shows.
pub fn microphones() -> Result<Vec<String>> {
    let sources = microphones_of(&mut Server::new()?)?;
    Ok(sources.iter().map(shown).collect())
}

/// Whether there is something that plays sound.
pub fn speakers() -> Result<bool> {
    let server = Server::new()?.ask(Command::GetServerInfo)?;
    // Without any, the server makes one up that nobody hears.
    Ok(chosen_now(&server, &Listen::Played).is_some_and(|name| name.as_c_str() != c"auto_null"))
}

fn microphones_of(server: &mut Server) -> Result<Vec<SourceInfo>> {
    let mut sources: Vec<SourceInfo> = server.ask(Command::GetSourceInfoList)?;
    // Each speaker is a source too, for what it plays.
    sources.retain(|source| source.monitor_of_sink_index.is_none());
    Ok(sources)
}

fn shown(source: &SourceInfo) -> String {
    let name = source.description.as_ref().unwrap_or(&source.name);
    name.to_string_lossy().into_owned()
}

/// Begins to listen. What is heard has two channels.
pub fn listen(to: &Listen) -> Result<Ear> {
    let mut server = Server::new()?;
    let source = match to {
        Listen::Played => PLAYED.to_owned(),
        Listen::Microphone(None) => protocol::DEFAULT_SOURCE.to_owned(),
        Listen::Microphone(Some(wanted)) => microphones_of(&mut server)?
            .into_iter()
            .find(|source| shown(source) == *wanted)
            .with_context(|| format!("\"{wanted}\" isn't connected"))?
            .name,
    };
    let mut chosen = match to {
        Listen::Microphone(Some(_)) => Some(source.clone()),
        _ => chosen_now(&server.ask(Command::GetServerInfo)?, to),
    };
    if *to == Listen::Microphone(None) {
        // Without a microphone the server can name what the speakers play.
        let real = microphones_of(&mut server)?;
        chosen = chosen.filter(|name| real.iter().any(|source| source.name == *name));
    }
    if chosen.is_none() {
        bail!(match to {
            Listen::Played => "no speakers or headphones",
            Listen::Microphone(_) => "no microphone",
        });
    }
    let changes = SubscriptionMask::SERVER | SubscriptionMask::SOURCE;
    server.agreed(Command::Subscribe(changes))?;
    let (sample_spec, channel_map) = stereo(SampleFormat::Float32Le, 48_000, 2);
    let begun: CreateRecordStreamReply = server
        .ask(Command::CreateRecordStream(RecordStreamParams {
            sample_spec,
            channel_map,
            source_name: Some(source),
            buffer_attr: BufferAttr {
                max_length: u32::MAX,
                // 10 ms, so that sound comes soon after it is heard.
                fragment_size: 480 * 8,
                ..Default::default()
            },
            flags: StreamFlags {
                // The rate of the device as it is. Sharecrab changes it better than the server does.
                fix_rate: true,
                adjust_latency: true,
                // The server must not go on with another device by itself.
                no_move: true,
                ..Default::default()
            },
            props: named(c"Recording"),
            ..Default::default()
        }))
        .with_context(|| match to {
            Listen::Played => "no speakers or headphones",
            Listen::Microphone(_) => "no microphone",
        })?;
    let mut ear = Hearing {
        rate: begun.sample_spec.sample_rate.max(1),
        channel: begun.channel,
        to: to.clone(),
        chosen,
        server,
        age: Duration::ZERO,
        age_asked: 0,
        chosen_asked: 0,
        until_age: 0,
        samples: Vec::new(),
    };
    ear.ask_age()?;
    Ok(Ear(ear))
}

fn named(what: &CStr) -> Props {
    let mut props = Props::new();
    props.set(Prop::MediaName, what);
    props
}

/// The speakers or the microphone that are the chosen ones now.
fn chosen_now(server: &ServerInfo, to: &Listen) -> Option<CString> {
    let name = match to {
        Listen::Played => &server.default_sink_name,
        Listen::Microphone(_) => &server.default_source_name,
    };
    name.clone().filter(|name| !name.is_empty())
}

pub struct Hearing {
    server: Server,
    rate: u32,
    channel: u32,
    to: Listen,
    /// The device by the server's name.
    chosen: Option<CString>,
    /// How long ago the last sound was heard when it came here.
    age: Duration,
    age_asked: u32,
    chosen_asked: u32,
    /// How many more samples come before the age is asked again.
    until_age: usize,
    samples: Vec<f32>,
}

impl Hearing {
    pub fn rate(&self) -> u32 {
        self.rate
    }

    fn is_by_name(&self) -> bool {
        matches!(self.to, Listen::Microphone(Some(_)))
    }

    fn ask_age(&mut self) -> Result<()> {
        let now = std::time::SystemTime::now();
        let channel = self.channel;
        let question = Command::GetRecordLatency(LatencyParams { channel, now });
        self.age_asked = self.server.send(&question)?;
        self.until_age = self.rate as usize;
        Ok(())
    }

    pub fn next(&mut self, wait: Duration) -> Result<Sensed<'_>> {
        if !self.server.wait(wait)? {
            return Ok(Sensed::Nothing);
        }
        match self.server.next()? {
            Message::Sound => {
                let bytes = self.server.body.as_chunks().0;
                self.samples.clear();
                self.samples.extend(bytes.iter().map(|b| f32::from_le_bytes(*b)));
                self.until_age = self.until_age.saturating_sub(self.samples.len() / 2);
                if self.until_age == 0 {
                    self.ask_age()?;
                }
                return Ok(Sensed::Sound {
                    samples: &self.samples,
                    age: self.age,
                });
            }
            Message::Answer(number) if number == self.age_asked => {
                let told: RecordLatency = self.server.answer()?;
                let waiting = (told.write_offset - told.read_offset).max(0) as u64;
                let waiting = waiting * 1_000_000 / (u64::from(self.rate) * 8);
                // What a speaker plays can be heard here before it is played.
                let age = (told.source_usec + waiting).saturating_sub(told.sink_usec);
                self.age = Duration::from_micros(age).min(Duration::from_secs(1));
            }
            Message::Answer(number) if number == self.chosen_asked => {
                if self.is_by_name() {
                    // Some servers don't say that a stream has lost its device.
                    let there: Vec<SourceInfo> = self.server.answer()?;
                    let mut names = there.iter().map(|source| &source.name);
                    if !names.any(|name| Some(name) == self.chosen.as_ref()) {
                        bail!("it was disconnected");
                    }
                } else if chosen_now(&self.server.answer()?, &self.to) != self.chosen {
                    return Ok(Sensed::AnotherIsChosen);
                }
            }
            Message::Told(Command::SubscribeEvent(_)) => {
                self.chosen_asked = self.server.send(&if self.is_by_name() {
                    Command::GetSourceInfoList
                } else {
                    Command::GetServerInfo
                })?;
            }
            Message::Told(Command::RecordStreamKilled(_)) => bail!("it was disconnected"),
            _ => {}
        }
        Ok(Sensed::Nothing)
    }
}

/// How much sound the server holds before it is played.
const AHEAD: Duration = Duration::from_millis(60);

/// Plays sound until it is dropped.
pub struct Speaker(Arc<Player>);

struct Player {
    /// Bytes for one second.
    rate: usize,
    playing: Mutex<Playing>,
}

#[derive(Default)]
struct Playing {
    /// None until the server is ready.
    line: Option<Line>,
    sound: VecDeque<u8>,
    paused: bool,
    ended: bool,
}

struct Line {
    socket: UnixStream,
    version: u16,
    channel: u32,
    /// How many bytes the server takes when it has none, and how many it still takes.
    most: usize,
    room: usize,
    /// It asks for no less than this.
    least: usize,
}

impl Line {
    /// The bytes that the server has and has not played. It does not tell of the last few: they
    /// are too little to ask for more.
    fn unheard(&self) -> usize {
        let has = self.most.saturating_sub(self.room);
        if has <= self.least { 0 } else { has }
    }
}

impl Speaker {
    /// Does not wait for the server. Sound for a computer without speakers goes nowhere.
    pub fn new(rate: u32, channels: u8) -> Result<Self> {
        if !(1..=2).contains(&channels) || !(8_000..=192_000).contains(&rate) {
            bail!("this sound cannot be played");
        }
        let player = Arc::new(Player {
            rate: rate as usize * usize::from(channels) * 2,
            playing: Mutex::default(),
        });
        let mine = player.clone();
        std::thread::Builder::new()
            .name("speaker".into())
            .spawn(move || {
                if let Err(error) = mine.run(rate, channels) {
                    let mut playing = mine.playing();
                    if !playing.ended {
                        log::warn!("sound stopped: {error:#}");
                    }
                    playing.ended = true;
                }
            })?;
        Ok(Self(player))
    }

    /// Puts sound behind what is there. More than some seconds is not kept. False: the
    /// speakers are gone.
    pub fn write(&self, samples: &[i16]) -> bool {
        let mut playing = self.0.playing();
        if !playing.ended && playing.sound.len() <= self.0.rate * 5 {
            let bytes = samples.iter().flat_map(|sample| sample.to_le_bytes());
            playing.sound.extend(bytes);
            playing.feed();
        }
        !playing.ended
    }

    /// How long the sound takes that is still to be heard.
    pub fn left(&self) -> Duration {
        let playing = self.0.playing();
        let sent = playing.line.as_ref().map_or(0, Line::unheard);
        Duration::from_secs_f64((playing.sound.len() + sent) as f64 / self.0.rate as f64)
    }

    /// Forgets what is still to be heard, and stays ready, also when it was paused.
    pub fn empty(&self) {
        let mut playing = self.0.playing();
        playing.sound.clear();
        playing.say(|channel| Command::FlushPlaybackStream(channel));
        if std::mem::take(&mut playing.paused) {
            playing.cork();
        }
    }

    pub fn pause(&self, paused: bool) {
        let mut playing = self.0.playing();
        playing.paused = paused;
        playing.cork();
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        let mut playing = self.0.playing();
        playing.ended = true;
        if let Some(line) = playing.line.take() {
            let _ = line.socket.shutdown(Shutdown::Both);
        }
    }
}

impl Player {
    fn playing(&self) -> MutexGuard<'_, Playing> {
        self.playing
            .lock()
            .unwrap_or_else(|broken| broken.into_inner())
    }

    fn run(&self, rate: u32, channels: u8) -> Result<()> {
        let mut server = Server::new()?;
        let (sample_spec, channel_map) = stereo(SampleFormat::S16Le, rate, channels);
        let bytes = |time: Duration| {
            let samples = u128::from(rate) * time.as_millis() / 1000;
            samples as u32 * u32::from(channels) * 2
        };
        let begun: CreatePlaybackStreamReply =
            server.ask(Command::CreatePlaybackStream(PlaybackStreamParams {
                sample_spec,
                channel_map,
                sink_name: Some(protocol::DEFAULT_SINK.to_owned()),
                buffer_attr: BufferAttr {
                    max_length: u32::MAX,
                    target_length: bytes(AHEAD),
                    pre_buffering: bytes(AHEAD / 6),
                    minimum_request_length: bytes(AHEAD / 6),
                    ..Default::default()
                },
                flags: StreamFlags {
                    adjust_latency: true,
                    ..Default::default()
                },
                props: named(c"Video"),
                ..Default::default()
            }))?;
        {
            let mut playing = self.playing();
            if playing.ended {
                return Ok(());
            }
            playing.line = Some(Line {
                socket: server.socket.get_ref().try_clone()?,
                version: server.version,
                channel: begun.channel,
                most: begun.requested_bytes as usize,
                room: begun.requested_bytes as usize,
                least: begun.buffer_attr.minimum_request_length as usize,
            });
            playing.cork();
            playing.feed();
        }
        loop {
            if !server.wait(Duration::from_secs(60))? {
                continue;
            }
            match server.next()? {
                Message::Told(Command::Request(more)) => {
                    let mut playing = self.playing();
                    if let Some(line) = &mut playing.line {
                        line.room += more.length as usize;
                    }
                    playing.feed();
                }
                Message::Told(Command::PlaybackStreamKilled(_)) => bail!("the speakers are gone"),
                _ => {}
            }
        }
    }
}

impl Playing {
    fn feed(&mut self) {
        let Some(line) = &mut self.line else {
            return;
        };
        // Whole samples of two channels.
        let count = line.room.min(self.sound.len()) / 4 * 4;
        if count == 0 {
            return;
        }
        let head = Descriptor {
            length: count as u32,
            channel: line.channel,
            offset: 0,
            flags: DescriptorFlags::empty(),
        };
        let mut message = Vec::with_capacity(protocol::DESCRIPTOR_SIZE + count);
        let sent = protocol::write_descriptor(&mut message, &head).is_ok() && {
            message.extend(self.sound.drain(..count));
            line.room -= count;
            line.socket.write_all(&message).is_ok()
        };
        self.ended |= !sent;
    }

    fn cork(&mut self) {
        let cork = self.paused;
        self.say(|channel| Command::CorkPlaybackStream(CorkStreamParams { channel, cork }));
    }

    fn say(&mut self, command: impl FnOnce(u32) -> Command) {
        let Some(line) = &mut self.line else {
            return;
        };
        let command = command(line.channel);
        self.ended |= send(&mut line.socket, 0, &command, line.version).is_err();
    }
}
