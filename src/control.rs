//! How `status`, `pause` and the commands that change the settings reach an `on` that runs:
//! over a port of this computer that only answers to those who can read a file of the owner.
//!
//! No answer means that nothing guards.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::files::{read_limited, write_private};

const LINE: u64 = 4096;
const REPLY: u64 = 1 << 16;
const READ: Duration = Duration::from_secs(1);
/// How long a question waits for the loop of `on` to answer it.
pub const ANSWER: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Stop everything for this many seconds.
    Pause(u64),
    EndPause,
    /// The list or the settings changed: read them again.
    Reload,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CordState {
    pub id: String,
    pub armed: bool,
}

/// What `on` says about itself at this moment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// guarding, triggered, paused or not guarding.
    pub phase: String,
    pub pid: u32,
    pub rules: Vec<String>,
    pub cords: Vec<CordState>,
    pub paused_until: Option<String>,
    /// When the list of devices was last read.
    pub seen: String,
    /// The last look failed, and since when it did not work, in seconds.
    pub blind_seconds: Option<u64>,
    pub off_allowed: bool,
    pub known_entries: usize,
    /// Seconds until a switch off that waits, if one does.
    pub off_in_seconds: Option<u64>,
    /// Switching off is held back for this many more seconds, after the start or waking up.
    pub off_held_back_seconds: Option<u64>,
    /// The lock was tried and the system does not confirm it.
    pub lock_unconfirmed: bool,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Status(Box<Snapshot>),
    Done(String),
    Failed(String),
}

#[derive(Serialize, Deserialize)]
struct Ask {
    token: String,
    request: Request,
}

#[derive(Serialize, Deserialize)]
struct Where {
    port: u16,
    token: String,
}

struct Job {
    request: Request,
    reply: SyncSender<Response>,
}

pub struct Server {
    jobs: Receiver<Job>,
    path: PathBuf,
}

fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    }))
}

/// Whether two texts are equal, in a time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |all, (x, y)| all | (x ^ y))
            == 0
}

impl Server {
    /// Listens on this computer and says where in `path`, readable by the owner only.
    pub fn start(path: PathBuf) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|error| error.to_string())?;
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        let token = new_token()?;
        let text = serde_json::to_vec(&Where {
            port,
            token: token.clone(),
        })
        .map_err(|error| error.to_string())?;
        write_private(&path, &text).map_err(|error| format!("{}: {error}", path.display()))?;
        let (sender, jobs) = mpsc::sync_channel::<Job>(8);
        thread::Builder::new()
            .name("tripplug-control".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    serve(stream, &token, &sender);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self { jobs, path })
    }

    /// Answers what was asked since the last time, with `handle`.
    pub fn poll(&self, handle: &mut dyn FnMut(Request) -> Response) {
        while let Ok(job) = self.jobs.try_recv() {
            let _ = job.reply.send(handle(job.request));
        }
    }

    /// The file that says where it listens goes away when `on` ends.
    pub fn end(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn serve(stream: TcpStream, token: &str, jobs: &SyncSender<Job>) {
    let _ = stream.set_read_timeout(Some(READ));
    let _ = stream.set_write_timeout(Some(READ));
    let mut line = String::new();
    if BufReader::new((&stream).take(LINE))
        .read_line(&mut line)
        .is_err()
    {
        return;
    }
    let answer = match serde_json::from_str::<Ask>(&line) {
        Ok(ask) if same(&ask.token, token) => {
            let (reply, wait) = mpsc::sync_channel(1);
            if jobs
                .try_send(Job {
                    request: ask.request,
                    reply,
                })
                .is_err()
            {
                Response::Failed("it is busy".into())
            } else {
                wait.recv_timeout(ANSWER)
                    .unwrap_or_else(|_| Response::Failed("it did not answer in time".into()))
            }
        }
        _ => Response::Failed("not allowed".into()),
    };
    let mut stream = stream;
    if let Ok(text) = serde_json::to_string(&answer) {
        let _ = writeln!(stream, "{text}");
    }
    let _ = stream.shutdown(Shutdown::Both);
}

/// Asks the `on` that wrote `path`. `Err` says why nothing answered.
pub fn ask(path: &Path, request: Request) -> Result<Response, String> {
    let bytes = read_limited(path, 1024)
        .map_err(|error| error.to_string())?
        .ok_or("on has not been started, or it ended")?;
    let place: Where =
        serde_json::from_slice(&bytes).map_err(|_| "its control file is not one".to_string())?;
    let address = SocketAddr::from(([127, 0, 0, 1], place.port));
    let mut stream = TcpStream::connect_timeout(&address, READ)
        .map_err(|error| format!("nothing answers: {error}"))?;
    stream
        .set_read_timeout(Some(ANSWER + READ))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(READ))
        .map_err(|error| error.to_string())?;
    let text = serde_json::to_string(&Ask {
        token: place.token,
        request,
    })
    .map_err(|error| error.to_string())?;
    writeln!(stream, "{text}").map_err(|error| error.to_string())?;
    let mut answer = String::new();
    BufReader::new((&stream).take(REPLY))
        .read_line(&mut answer)
        .map_err(|error| format!("no answer: {error}"))?;
    serde_json::from_str(&answer).map_err(|_| "its answer is not one".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serve_for(server: &Server, seconds: u64) -> thread::JoinHandle<()> {
        let _ = (server, seconds);
        thread::spawn(|| {})
    }

    fn run_server(path: PathBuf, answers: usize) -> (thread::JoinHandle<Vec<Request>>, PathBuf) {
        let server = Server::start(path.clone()).unwrap();
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            let started = std::time::Instant::now();
            while seen.len() < answers && started.elapsed() < Duration::from_secs(10) {
                server.poll(&mut |request| {
                    seen.push(request.clone());
                    match request {
                        Request::Status => Response::Status(Box::new(Snapshot {
                            phase: "guarding".into(),
                            pid: 7,
                            ..Snapshot::default()
                        })),
                        _ => Response::Done("ok".into()),
                    }
                });
                thread::sleep(Duration::from_millis(5));
            }
            server.end();
            seen
        });
        (handle, path)
    }

    #[test]
    fn a_question_is_answered_by_the_loop_that_runs() {
        let directory = tempfile::tempdir().unwrap();
        let (handle, path) = run_server(directory.path().join("control.json"), 3);
        let Response::Status(snapshot) = ask(&path, Request::Status).unwrap() else {
            panic!("not a status");
        };
        assert_eq!((snapshot.phase.as_str(), snapshot.pid), ("guarding", 7));
        assert_eq!(
            ask(&path, Request::Pause(60)).unwrap(),
            Response::Done("ok".into())
        );
        assert_eq!(
            ask(&path, Request::EndPause).unwrap(),
            Response::Done("ok".into())
        );
        assert_eq!(
            handle.join().unwrap(),
            [Request::Status, Request::Pause(60), Request::EndPause]
        );
        assert!(!path.exists(), "the file goes away when it ends");
    }

    #[test]
    fn nobody_answers_when_on_is_not_there() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.json");
        assert!(
            ask(&path, Request::Status)
                .unwrap_err()
                .contains("not been started")
        );
        std::fs::write(&path, "x").unwrap();
        assert!(ask(&path, Request::Status).is_err());
        std::fs::write(&path, r#"{"port":1,"token":"t"}"#).unwrap();
        assert!(
            ask(&path, Request::Status)
                .unwrap_err()
                .contains("nothing answers")
        );
    }

    #[test]
    fn a_question_without_the_token_is_not_answered() {
        let directory = tempfile::tempdir().unwrap();
        let (handle, path) = run_server(directory.path().join("control.json"), 1);
        let place: Where = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let wrong = Where {
            port: place.port,
            token: "0".repeat(32),
        };
        std::fs::write(&path, serde_json::to_vec(&wrong).unwrap()).unwrap();
        assert_eq!(
            ask(&path, Request::Pause(5)).unwrap(),
            Response::Failed("not allowed".into())
        );
        std::fs::write(&path, serde_json::to_vec(&place).unwrap()).unwrap();
        assert!(matches!(
            ask(&path, Request::Status),
            Ok(Response::Status(_))
        ));
        assert_eq!(handle.join().unwrap(), [Request::Status]);
    }

    #[test]
    fn a_garbled_question_is_not_answered_and_does_not_hold_it_up() {
        let directory = tempfile::tempdir().unwrap();
        let (handle, path) = run_server(directory.path().join("control.json"), 1);
        let place: Where = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", place.port)).unwrap();
        stream.write_all(b"not json\n").unwrap();
        let mut answer = String::new();
        BufReader::new(&stream).read_line(&mut answer).unwrap();
        assert!(answer.contains("not allowed"), "{answer}");
        assert!(matches!(
            ask(&path, Request::Status),
            Ok(Response::Status(_))
        ));
        handle.join().unwrap();
    }

    #[test]
    fn a_silent_connection_does_not_block_the_next_one() {
        let directory = tempfile::tempdir().unwrap();
        let (handle, path) = run_server(directory.path().join("control.json"), 1);
        let place: Where = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let _silent = TcpStream::connect(("127.0.0.1", place.port)).unwrap();
        let started = std::time::Instant::now();
        assert!(matches!(
            ask(&path, Request::Status),
            Ok(Response::Status(_))
        ));
        assert!(started.elapsed() < Duration::from_secs(5));
        handle.join().unwrap();
        let _ = serve_for;
    }

    #[test]
    fn tokens_are_long_and_different_and_compared_whole() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(same(&a, &a));
        assert!(!same(&a, &b));
        assert!(!same("ab", "abc"));
    }

    #[test]
    fn the_file_that_says_where_it_listens_is_private() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("c.json");
        let server = Server::start(path.clone()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        server.end();
    }
}
