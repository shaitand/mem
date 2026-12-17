// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The configured-server form of the meaning component (SPEC.md sections 6.1
//! and 6.5).
//!
//! An embedding endpoint the user sets. No address is built in, and the
//! program contacts no address that is not written in its configuration:
//! the client here follows no redirect and uses no proxy taken from the
//! environment.
//!
//! - The server is called with `POST <address>` and the body
//!   `{"model": <name>, "input": [<text>, ...]}`, at most `EMBED_BATCH`
//!   texts, and must answer `{"data": [{"embedding": [..]}, ...]}` in the
//!   same order within `EMBED_TIMEOUT`.
//! - A key, if any, is read from the environment variable the configuration
//!   names, each time it is needed. It is never stored or logged.
//! - A failure is: no answer in time, a status other than 200, a wrong
//!   count, or a vector that is not finite or not of the stored length.
//!   Every failure is a `MeaningFailure` for the whole call: the point that
//!   asked runs as with none (section 6.5), and the next call is tried
//!   afresh.
//! - The component id is the address, the model name and the vector length.
//! - The vectors of the first eight calibration sentences are stored at
//!   install and asked for again later; a cosine below 0.999 to a stored
//!   one is a change of component ([`check_probes`]).
//!
//! In tests the only server is one the test itself starts on this machine.

use crate::calibration::CalibrationFile;
use crate::select::unit_vector;
use mem_types::config::SERVER_PROBE_COSINE;
use mem_types::{
    Calibration, ComponentId, Config, EmbedUse, MeaningComponent, MeaningFailure, MeaningVector,
    cosine,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;

/// The start of the id of every configured server.
const ID_PREFIX: &str = "server:";

/// The text sent to learn the length of a server's vectors at install.
const LENGTH_PROBE: &str = "What length are the vectors of this model?";

/// The chosen values a configured server is called with (section 24).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerLimits {
    /// `EMBED_BATCH`: the most texts in one call. A value below 1 is taken
    /// as 1.
    pub embed_batch: usize,
    /// `EMBED_TIMEOUT` at a point.
    pub timeout_point: Duration,
    /// `EMBED_TIMEOUT` in bulk work.
    pub timeout_bulk: Duration,
}

impl ServerLimits {
    /// The values of a configuration (section 30.4), whose two time limits
    /// are in milliseconds.
    pub fn from_config(config: &Config) -> Self {
        ServerLimits {
            embed_batch: usize::try_from(config.embed_batch).unwrap_or(usize::MAX),
            timeout_point: Duration::from_millis(config.embed_timeout),
            timeout_bulk: Duration::from_millis(config.embed_timeout_bulk),
        }
    }

    /// The time limit of a call made for this use.
    fn timeout(&self, used_for: EmbedUse) -> Duration {
        match used_for {
            EmbedUse::Point => self.timeout_point,
            EmbedUse::Bulk => self.timeout_bulk,
        }
    }
}

impl Default for ServerLimits {
    /// The default chosen values.
    fn default() -> Self {
        ServerLimits::from_config(&Config::default())
    }
}

/// The id of a configured server (section 6.1: "the component id is the
/// address, the model name and the vector length"), written so that the
/// three can be read back from it without doubt.
pub fn server_component_id(address: &str, model: &str, dimensions: usize) -> ComponentId {
    let parts = serde_json::json!([address, model, dimensions]);
    ComponentId(format!("{ID_PREFIX}{parts}"))
}

/// The address, the model name and the vector length in the id of a
/// configured server, or nothing for any other id.
pub fn server_id_parts(id: &ComponentId) -> Option<(String, String, usize)> {
    let parts = id.as_str().strip_prefix(ID_PREFIX)?;
    serde_json::from_str(parts).ok()
}

/// The body of a call (section 6.1).
#[derive(Serialize)]
struct Ask<'a> {
    model: &'a str,
    input: &'a [&'a str],
}

/// The answer to a call. Other fields a server sends are not read.
#[derive(Deserialize)]
struct Answer {
    data: Vec<AnswerEntry>,
}

/// One entry of an answer.
#[derive(Deserialize)]
struct AnswerEntry {
    embedding: Vec<f64>,
}

/// The configured-server form of the meaning component (section 6.1,
/// second row of the table of forms).
pub struct ServerComponent {
    address: String,
    model: String,
    key_env: Option<String>,
    dimensions: usize,
    id: ComponentId,
    limits: ServerLimits,
    agent: ureq::Agent,
    /// Where the key is read from, by the name of the variable. The
    /// environment; tests give another source.
    key_source: fn(&str) -> Option<String>,
}

impl fmt::Debug for ServerComponent {
    /// The key is not part of the value and is not printed; the name of
    /// the variable it is read from is.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerComponent")
            .field("address", &self.address)
            .field("model", &self.model)
            .field("key_env", &self.key_env)
            .field("dimensions", &self.dimensions)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// The key in the environment variable `name`, if it is set.
fn key_from_environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// A client that goes to the address it is given and nowhere else: it
/// follows no redirect, and it takes no proxy from the environment.
fn new_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .build()
        .into()
}

/// The most bytes an answer for `texts` vectors of `dimensions` numbers is
/// read to: room for every number written at length, and a floor for
/// whatever else a server sends beside them.
fn answer_limit(texts: usize, dimensions: usize) -> u64 {
    const FLOOR: u64 = 1 << 20;
    const CEILING: u64 = 1 << 30;
    const PER_NUMBER: u64 = 40;
    let numbers = (texts as u64).saturating_mul(dimensions as u64);
    numbers
        .saturating_mul(PER_NUMBER)
        .saturating_add(FLOOR)
        .min(CEILING)
}

impl ServerComponent {
    /// The component for a server whose vector length is already known:
    /// from the stored component id ([`server_id_parts`]). Nothing is sent.
    pub fn with_dimensions(
        address: &str,
        model: &str,
        key_env: Option<&str>,
        dimensions: usize,
        limits: ServerLimits,
    ) -> Self {
        ServerComponent {
            address: address.to_owned(),
            model: model.to_owned(),
            key_env: key_env.map(str::to_owned),
            dimensions,
            id: server_component_id(address, model, dimensions),
            limits,
            agent: new_agent(),
            key_source: key_from_environment,
        }
    }

    /// The component for a server that is being installed: one text is
    /// sent, as bulk work, to learn the length of its vectors, which
    /// becomes part of the component id. A server that does not answer
    /// cannot be installed.
    pub fn install(
        address: &str,
        model: &str,
        key_env: Option<&str>,
        limits: ServerLimits,
    ) -> Result<Self, MeaningFailure> {
        Self::install_with(address, model, key_env, limits, key_from_environment)
    }

    /// [`Self::install`] with the source of the key given.
    fn install_with(
        address: &str,
        model: &str,
        key_env: Option<&str>,
        limits: ServerLimits,
        key_source: fn(&str) -> Option<String>,
    ) -> Result<Self, MeaningFailure> {
        let mut component = Self::with_dimensions(address, model, key_env, 0, limits);
        component.key_source = key_source;
        let answer = component.call(&[LENGTH_PROBE], limits.timeout_bulk)?;
        let dimensions = answer.first().map_or(0, Vec::len);
        if dimensions == 0 {
            return Err(component.failure("the server gave a vector with no numbers"));
        }
        component.dimensions = dimensions;
        component.id = server_component_id(address, model, dimensions);
        Ok(component)
    }

    /// The address the component posts to.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The model name it sends.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// A failure of this server, for the log and the health check.
    fn failure(&self, what: impl fmt::Display) -> MeaningFailure {
        MeaningFailure {
            message: format!("the server at {} failed: {what}", self.address),
        }
    }

    /// One call: at most `EMBED_BATCH` texts, one answer in the same
    /// order. The numbers are given back as they came; the caller checks
    /// their length.
    fn call(&self, texts: &[&str], timeout: Duration) -> Result<Vec<Vec<f64>>, MeaningFailure> {
        let key = self
            .key_env
            .as_deref()
            .and_then(self.key_source)
            .filter(|key| !key.is_empty());
        // What went wrong is reported without the key, whatever the text of
        // the error holds.
        let report = |what: String| match &key {
            Some(key) => self.failure(what.replace(key.as_str(), "(the key)")),
            None => self.failure(what),
        };
        let mut request = self
            .agent
            .post(&self.address)
            .config()
            .timeout_global(Some(timeout))
            .build();
        if let Some(key) = &key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let mut response = request
            .send_json(Ask {
                model: &self.model,
                input: texts,
            })
            .map_err(|error| report(format!("no answer ({error})")))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(report(format!("it answered with the status {status}")));
        }
        let answer: Answer = response
            .body_mut()
            .with_config()
            .limit(answer_limit(texts.len(), self.dimensions))
            .read_json()
            .map_err(|error| report(format!("its answer could not be read ({error})")))?;
        if answer.data.len() != texts.len() {
            return Err(report(format!(
                "it gave {} vectors for {} texts",
                answer.data.len(),
                texts.len()
            )));
        }
        Ok(answer.data.into_iter().map(|e| e.embedding).collect())
    }
}

impl MeaningComponent for ServerComponent {
    /// The address, the model name and the vector length (section 6.1).
    fn id(&self) -> Option<ComponentId> {
        Some(self.id.clone())
    }

    /// The stored length of the server's vectors.
    fn dimensions(&self) -> usize {
        self.dimensions
    }

    /// The vectors of the texts, asked for in calls of at most
    /// `EMBED_BATCH` texts, each within the `EMBED_TIMEOUT` of the use.
    ///
    /// A text that is empty is not sent and has no vector. Any failure of
    /// section 6.1 fails the whole call: no answer in time, a status other
    /// than 200, a wrong count, a vector that is not finite or not of the
    /// stored length. A vector of the right length with no direction has no
    /// vector to give and is missing.
    fn embed(
        &self,
        texts: &[&str],
        used_for: EmbedUse,
    ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
        let timeout = self.limits.timeout(used_for);
        let mut vectors: Vec<Option<MeaningVector>> = vec![None; texts.len()];
        let sent: Vec<usize> = (0..texts.len())
            .filter(|at| !texts[*at].trim().is_empty())
            .collect();
        for batch in sent.chunks(self.limits.embed_batch.max(1)) {
            let batch_texts: Vec<&str> = batch.iter().map(|at| texts[*at]).collect();
            let answer = self.call(&batch_texts, timeout)?;
            for (at, numbers) in batch.iter().zip(answer) {
                if numbers.len() != self.dimensions {
                    return Err(self.failure(format!(
                        "it gave a vector of {} numbers, and the stored length is {}",
                        numbers.len(),
                        self.dimensions
                    )));
                }
                // Stored vectors are single precision; a number too large
                // for one becomes infinite here and is refused below.
                let values: Vec<f32> = numbers.iter().map(|n| *n as f32).collect();
                if values.iter().any(|v| !v.is_finite()) {
                    return Err(self.failure("it gave a vector that is not finite"));
                }
                vectors[*at] = unit_vector(&self.id, &values, self.dimensions);
            }
        }
        Ok(vectors)
    }
}

/// What asking for the stored sentences again showed (section 6.1).
#[derive(Clone, Debug, PartialEq)]
pub enum ProbeOutcome {
    /// Every sentence came back at a cosine of at least 0.999 to its stored
    /// vector, or no vectors are stored for this calibration (the built-in
    /// table keeps none).
    Same,
    /// A change of component: the system runs as with none until
    /// `mem recompute` is run.
    Changed {
        /// The number of the first sentence that differs, from 1.
        sentence: usize,
        /// Its cosine to the stored vector, where the two can be compared.
        cosine: Option<f64>,
    },
    /// The component did not answer. That is a failure, not a change: the
    /// point runs as with none and the check is made again later.
    Failed(MeaningFailure),
}

/// Asks the component again for the vectors of the first eight calibration
/// sentences and compares each with the one stored at install (section
/// 6.1, last bullet). A cosine below `SERVER_PROBE_COSINE` (0.999) to a
/// stored one is a change of component. So is a component whose id is not
/// the calibrated one.
///
/// It is run when the store process starts and every `MEANING_CHECK`
/// rounds; when, and with which time limit, is the caller's.
pub fn check_probes(
    component: &dyn MeaningComponent,
    calibration: &Calibration,
    file: &CalibrationFile,
    used_for: EmbedUse,
) -> ProbeOutcome {
    if calibration.probes.is_empty() {
        return ProbeOutcome::Same;
    }
    if component.id().as_ref() != Some(&calibration.component) {
        return ProbeOutcome::Changed {
            sentence: 1,
            cosine: None,
        };
    }
    let mut sentences = file.probe_sentences();
    sentences.truncate(calibration.probes.len());
    let asked = match component.embed(&sentences, used_for) {
        Ok(asked) => asked,
        Err(failure) => return ProbeOutcome::Failed(failure),
    };
    for (at, stored) in calibration.probes.iter().enumerate() {
        let found = asked.get(at).and_then(Option::as_ref);
        let cos = found.and_then(|found| {
            (found.by == stored.by)
                .then(|| cosine(&found.values, &stored.values))
                .flatten()
        });
        if !cos.is_some_and(|cos| cos >= SERVER_PROBE_COSINE) {
            return ProbeOutcome::Changed {
                sentence: at + 1,
                cosine: cos,
            };
        }
    }
    ProbeOutcome::Same
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::calibration::tests::Scripted;
    use crate::calibration::{CalibrationValues, calibrate};
    use mem_types::dot;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Instant;

    /// One request as the test server saw it.
    #[derive(Clone, Debug)]
    pub(crate) struct Seen {
        pub(crate) method: String,
        pub(crate) path: String,
        pub(crate) headers: Vec<(String, String)>,
        pub(crate) body: String,
    }

    impl Seen {
        pub(crate) fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }

        /// The texts of the body's `input`.
        pub(crate) fn input(&self) -> Vec<String> {
            let body: serde_json::Value = serde_json::from_str(&self.body).expect("a JSON body");
            body["input"]
                .as_array()
                .expect("an input array")
                .iter()
                .map(|t| t.as_str().expect("a text").to_owned())
                .collect()
        }
    }

    /// What the test server does with a request.
    pub(crate) enum Respond {
        /// Answers with this status and this body.
        Json(u16, String),
        /// Answers with this status and these extra header lines.
        Headers(u16, Vec<String>),
        /// Waits this long and then answers 200 with this body.
        Slow(Duration, String),
        /// Never answers: holds the connection until the test ends.
        Hang,
        /// Closes the connection without a word.
        Close,
    }

    /// A small HTTP server for one test, on 127.0.0.1 with a port the
    /// system assigns. It is shut down when the value is dropped.
    pub(crate) struct TestServer {
        address: String,
        seen: Arc<Mutex<Vec<Seen>>>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl TestServer {
        /// Starts a server that answers each request with what `respond`
        /// gives for it and for the number of requests seen before it.
        pub(crate) fn start(respond: impl Fn(&Seen, usize) -> Respond + Send + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a port on this machine");
            let port = listener.local_addr().expect("an address").port();
            listener.set_nonblocking(true).expect("non-blocking");
            let seen = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let (seen_in, stop_in) = (Arc::clone(&seen), Arc::clone(&stop));
            let thread = std::thread::spawn(move || {
                while !stop_in.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => serve_one(stream, &respond, &seen_in, &stop_in),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            });
            TestServer {
                address: format!("http://127.0.0.1:{port}/v1/embeddings"),
                seen,
                stop,
                thread: Some(thread),
            }
        }

        /// A server that answers every request rightly with `vector_of`.
        pub(crate) fn answering(vector_of: fn(&str) -> Vec<f64>) -> Self {
            Self::start(move |seen, _| Respond::Json(200, answer_for(&seen.input(), vector_of)))
        }

        pub(crate) fn address(&self) -> &str {
            &self.address
        }

        pub(crate) fn seen(&self) -> Vec<Seen> {
            self.seen.lock().expect("not poisoned").clone()
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                // A server thread that panicked has nothing more to tell.
                let _ = thread.join();
            }
        }
    }

    /// Reads one request, records it and answers it.
    fn serve_one(
        mut stream: TcpStream,
        respond: &impl Fn(&Seen, usize) -> Respond,
        seen: &Mutex<Vec<Seen>>,
        stop: &AtomicBool,
    ) {
        let Some(request) = read_request(&mut stream) else {
            return;
        };
        let before = {
            let mut all = seen.lock().expect("not poisoned");
            all.push(request.clone());
            all.len() - 1
        };
        let answer = |status: u16, extra: &[String], body: &str| {
            let mut text = format!(
                "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for line in extra {
                text.push_str(line);
                text.push_str("\r\n");
            }
            text.push_str("\r\n");
            text.push_str(body);
            text
        };
        let text = match respond(&request, before) {
            Respond::Json(status, body) => answer(status, &[], &body),
            Respond::Headers(status, extra) => answer(status, &extra, ""),
            Respond::Slow(wait, body) => {
                let until = Instant::now() + wait;
                while Instant::now() < until && !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                answer(200, &[], &body)
            }
            Respond::Hang => {
                let until = Instant::now() + Duration::from_secs(30);
                while Instant::now() < until && !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                return;
            }
            Respond::Close => return,
        };
        // The client may have given up already; that is its affair.
        let _ = stream.write_all(text.as_bytes());
        let _ = stream.flush();
    }

    /// Reads the head and the body of one request.
    fn read_request(stream: &mut TcpStream) -> Option<Seen> {
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        let head_end = loop {
            if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            let n = stream.read(&mut buffer).ok()?;
            if n == 0 {
                return None;
            }
            bytes.extend_from_slice(&buffer[..n]);
        };
        let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let method = first.next()?.to_owned();
        let path = first.next()?.to_owned();
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
            .collect();
        let length: usize = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.parse().ok())
            .unwrap_or(0);
        while bytes.len() < head_end + length {
            let n = stream.read(&mut buffer).ok()?;
            if n == 0 {
                return None;
            }
            bytes.extend_from_slice(&buffer[..n]);
        }
        Some(Seen {
            method,
            path,
            headers,
            body: String::from_utf8_lossy(&bytes[head_end..head_end + length]).into_owned(),
        })
    }

    /// The body of a right answer for these texts.
    pub(crate) fn answer_for(texts: &[String], vector_of: fn(&str) -> Vec<f64>) -> String {
        let data: Vec<serde_json::Value> = texts
            .iter()
            .map(|text| serde_json::json!({"object": "embedding", "embedding": vector_of(text)}))
            .collect();
        serde_json::json!({"object": "list", "data": data, "model": "test-model"}).to_string()
    }

    /// A vector of three numbers that tells texts apart by their length
    /// and their first letter. It is not of length 1: the component scales
    /// it.
    pub(crate) fn plain_vector(text: &str) -> Vec<f64> {
        let first = text.bytes().next().map_or(0.0, f64::from) - 96.0;
        vec![text.len() as f64, first, 1.0]
    }

    fn limits(batch: usize, point_ms: u64, bulk_ms: u64) -> ServerLimits {
        ServerLimits {
            embed_batch: batch,
            timeout_point: Duration::from_millis(point_ms),
            timeout_bulk: Duration::from_millis(bulk_ms),
        }
    }

    /// A component for the test server with vectors of three numbers and
    /// time limits long enough for a busy machine.
    fn component(server: &TestServer, batch: usize) -> ServerComponent {
        ServerComponent::with_dimensions(
            server.address(),
            "test-model",
            None,
            3,
            limits(batch, 10_000, 20_000),
        )
    }

    fn scaled(values: &[f64]) -> Vec<f32> {
        let length = values.iter().map(|v| v * v).sum::<f64>().sqrt();
        values.iter().map(|v| (v / length) as f32).collect()
    }

    const TEST_KEY: &str = "test-key-7f3a9c";

    fn test_key_source(name: &str) -> Option<String> {
        (name == "MEM_TEST_EMBED_KEY").then(|| TEST_KEY.to_owned())
    }

    #[test]
    fn r6_1_server_1_texts_are_posted_as_model_and_input_and_answered_in_the_same_order() {
        let server = TestServer::answering(plain_vector);
        let component = component(&server, 64);
        let texts = ["alpha", "be", "gamma ray"];
        let vectors = component
            .embed(&texts, EmbedUse::Point)
            .expect("the server answers");
        let seen = server.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].path, "/v1/embeddings");
        let body: serde_json::Value = serde_json::from_str(&seen[0].body).expect("a JSON body");
        assert_eq!(
            body,
            serde_json::json!({"model": "test-model", "input": ["alpha", "be", "gamma ray"]})
        );
        // One vector per text, in the order asked, scaled to length 1 and
        // carrying the component's id.
        assert_eq!(vectors.len(), 3);
        for (text, vector) in texts.iter().zip(&vectors) {
            let vector = vector.as_ref().expect("a vector");
            assert_eq!(vector.values, scaled(&plain_vector(text)), "{text}");
            assert_eq!(Some(&vector.by), component.id().as_ref());
            let length = dot(&vector.values, &vector.values)
                .expect("same length")
                .sqrt();
            assert!((length - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn r6_1_server_1_at_most_embed_batch_texts_go_in_one_call() {
        let server = TestServer::answering(plain_vector);
        let component = component(&server, 2);
        let texts = ["a", "bb", "ccc", "dddd", "eeeee"];
        let vectors = component
            .embed(&texts, EmbedUse::Bulk)
            .expect("the server answers");
        let calls: Vec<Vec<String>> = server.seen().iter().map(Seen::input).collect();
        assert_eq!(calls, [vec!["a", "bb"], vec!["ccc", "dddd"], vec!["eeeee"]]);
        for (text, vector) in texts.iter().zip(&vectors) {
            assert_eq!(
                vector.as_ref().expect("a vector").values,
                scaled(&plain_vector(text))
            );
        }
        // A batch size below 1 is taken as 1 and does not stall.
        let single = self::component(&server, 0);
        assert_eq!(
            single
                .embed(&["x", "yy"], EmbedUse::Bulk)
                .expect("answers")
                .len(),
            2
        );
    }

    #[test]
    fn r6_1_server_1_an_empty_text_is_not_sent_and_has_no_vector() {
        let server = TestServer::answering(plain_vector);
        let component = component(&server, 64);
        let vectors = component
            .embed(&["", "word", "  \n"], EmbedUse::Point)
            .expect("the server answers");
        assert_eq!(vectors[0], None);
        assert!(vectors[1].is_some());
        assert_eq!(vectors[2], None);
        assert_eq!(server.seen().len(), 1);
        assert_eq!(server.seen()[0].input(), ["word"]);
        // Nothing to ask is no call at all.
        assert_eq!(component.embed(&[], EmbedUse::Point), Ok(Vec::new()));
        assert_eq!(component.embed(&[""], EmbedUse::Point), Ok(vec![None]));
        assert_eq!(server.seen().len(), 1);
    }

    #[test]
    fn r6_1_server_1_no_answer_within_embed_timeout_is_a_failure_and_not_a_hang() {
        let server = TestServer::start(|_, _| Respond::Hang);
        let component = ServerComponent::with_dimensions(
            server.address(),
            "test-model",
            None,
            3,
            limits(64, 200, 400),
        );
        let started = Instant::now();
        let result = component.embed(&["a text"], EmbedUse::Point);
        let waited = started.elapsed();
        let failure = result.expect_err("no answer in time is a failure");
        assert!(failure.message.contains("no answer"), "{failure}");
        assert!(waited >= Duration::from_millis(150), "{waited:?}");
        assert!(waited < Duration::from_secs(10), "{waited:?}");
    }

    #[test]
    fn r24_embed_timeout_is_short_at_a_point_and_long_in_bulk_work() {
        let server = TestServer::start(|seen, _| {
            Respond::Slow(
                Duration::from_millis(1_000),
                answer_for(&seen.input(), plain_vector),
            )
        });
        let component = ServerComponent::with_dimensions(
            server.address(),
            "test-model",
            None,
            3,
            limits(64, 150, 30_000),
        );
        // The same slow answer is too late at a point and in time for bulk
        // work.
        assert!(component.embed(&["a text"], EmbedUse::Point).is_err());
        let vectors = component
            .embed(&["a text"], EmbedUse::Bulk)
            .expect("in time for bulk work");
        assert!(vectors[0].is_some());
        // The default limits are the chosen values of section 24.
        let defaults = ServerLimits::default();
        assert_eq!(defaults.embed_batch, 64);
        assert_eq!(defaults.timeout_point, Duration::from_millis(800));
        assert_eq!(defaults.timeout_bulk, Duration::from_secs(10));
    }

    #[test]
    fn r6_1_server_2_the_key_is_read_from_the_named_variable_and_sent_with_the_call() {
        let server = TestServer::answering(plain_vector);
        let mut with_key = ServerComponent::with_dimensions(
            server.address(),
            "test-model",
            Some("MEM_TEST_EMBED_KEY"),
            3,
            limits(64, 10_000, 20_000),
        );
        with_key.key_source = test_key_source;
        with_key
            .embed(&["a text"], EmbedUse::Point)
            .expect("the server answers");
        assert_eq!(
            server.seen()[0].header("authorization"),
            Some(format!("Bearer {TEST_KEY}").as_str())
        );
        // No variable named, or a variable that is not set: no key is sent.
        let without = component(&server, 64);
        without
            .embed(&["a text"], EmbedUse::Point)
            .expect("the server answers");
        assert_eq!(server.seen()[1].header("authorization"), None);
        let mut unset = ServerComponent::with_dimensions(
            server.address(),
            "test-model",
            Some("MEM_TEST_SOME_OTHER_VARIABLE"),
            3,
            limits(64, 10_000, 20_000),
        );
        unset.key_source = test_key_source;
        unset
            .embed(&["a text"], EmbedUse::Point)
            .expect("the server answers");
        assert_eq!(server.seen()[2].header("authorization"), None);
    }

    #[test]
    fn r6_1_server_2_the_key_is_never_kept_in_the_component_its_id_or_a_failure() {
        // A server that sends the key back in a body that cannot be read.
        let server = TestServer::start(|seen, _| {
            let key = seen.header("authorization").unwrap_or("").to_owned();
            Respond::Json(500, format!("{{\"error\": \"bad key {key}\"}}"))
        });
        let mut component = ServerComponent::with_dimensions(
            server.address(),
            "test-model",
            Some("MEM_TEST_EMBED_KEY"),
            3,
            limits(64, 10_000, 20_000),
        );
        component.key_source = test_key_source;
        let failure = component
            .embed(&["a text"], EmbedUse::Point)
            .expect_err("a status of 500");
        assert!(!failure.message.contains(TEST_KEY), "{failure}");
        assert!(!format!("{component:?}").contains(TEST_KEY));
        assert!(format!("{component:?}").contains("MEM_TEST_EMBED_KEY"));
        let id = component.id().expect("an id");
        assert!(!id.as_str().contains(TEST_KEY));
        // A key that cannot be sent as a header is a failure that does not
        // show it.
        fn broken_key(_: &str) -> Option<String> {
            Some(format!("{TEST_KEY}\nsecond line"))
        }
        component.key_source = broken_key;
        let failure = component
            .embed(&["a text"], EmbedUse::Point)
            .expect_err("the key cannot be sent");
        assert!(!failure.message.contains(TEST_KEY), "{failure}");
    }

    #[test]
    fn r6_1_server_3_a_status_other_than_200_is_a_failure() {
        for status in [201_u16, 400, 401, 404, 429, 500, 503] {
            let server = TestServer::start(move |seen, _| {
                Respond::Json(status, answer_for(&seen.input(), plain_vector))
            });
            let failure = component(&server, 64)
                .embed(&["a text"], EmbedUse::Point)
                .expect_err("only 200 is an answer");
            assert!(failure.message.contains(&status.to_string()), "{failure}");
        }
    }

    #[test]
    fn r6_1_server_3_a_wrong_count_is_a_failure() {
        // One vector too few, and one too many.
        for extra in [false, true] {
            let server = TestServer::start(move |seen, _| {
                let mut texts = seen.input();
                if extra {
                    texts.push("one more".to_owned());
                } else {
                    texts.pop();
                }
                Respond::Json(200, answer_for(&texts, plain_vector))
            });
            let failure = component(&server, 64)
                .embed(&["first", "second"], EmbedUse::Point)
                .expect_err("a wrong count");
            assert!(failure.message.contains("for 2 texts"), "{failure}");
        }
    }

    #[test]
    fn r6_1_server_3_a_vector_not_of_the_stored_length_is_a_failure() {
        let server = TestServer::answering(|_| vec![1.0, 2.0, 3.0, 4.0]);
        let failure = component(&server, 64)
            .embed(&["a text"], EmbedUse::Point)
            .expect_err("four numbers where three are stored");
        assert!(failure.message.contains("stored length is 3"), "{failure}");
        // One wrong vector among right ones fails the whole call.
        let server = TestServer::answering(|text| {
            if text == "odd" {
                vec![1.0, 2.0]
            } else {
                plain_vector(text)
            }
        });
        assert!(
            component(&server, 64)
                .embed(&["fine", "odd", "fine too"], EmbedUse::Point)
                .is_err()
        );
    }

    #[test]
    fn r6_1_server_3_a_vector_that_is_not_finite_is_a_failure() {
        // A number too large for a stored vector.
        let server = TestServer::answering(|_| vec![1.0e300, 2.0, 3.0]);
        let failure = component(&server, 64)
            .embed(&["a text"], EmbedUse::Point)
            .expect_err("not finite once stored");
        assert!(failure.message.contains("not finite"), "{failure}");
        // What is not a number at all cannot be read as an answer.
        let server = TestServer::start(|_, _| {
            Respond::Json(
                200,
                "{\"data\": [{\"embedding\": [NaN, 1.0, 2.0]}]}".to_owned(),
            )
        });
        assert!(
            component(&server, 64)
                .embed(&["a text"], EmbedUse::Point)
                .is_err()
        );
        let server = TestServer::start(|_, _| {
            Respond::Json(
                200,
                "{\"data\": [{\"embedding\": [null, 1.0, 2.0]}]}".to_owned(),
            )
        });
        assert!(
            component(&server, 64)
                .embed(&["a text"], EmbedUse::Point)
                .is_err()
        );
    }

    #[test]
    fn r6_1_server_3_a_non_answer_is_a_failure() {
        let bodies = [
            "",
            "not json at all",
            "<html><body>502 Bad Gateway</body></html>",
            "{}",
            "{\"data\": \"none\"}",
            "{\"data\": [{\"vector\": [1, 2, 3]}]}",
            "{\"data\": [{\"embedding\": \"abc\"}]}",
            "{\"data\": [{\"embedding\": [1, 2, 3]}",
            "[[1, 2, 3]]",
        ];
        for body in bodies {
            let server = TestServer::start(move |_, _| Respond::Json(200, body.to_owned()));
            let result = component(&server, 64).embed(&["a text"], EmbedUse::Point);
            assert!(result.is_err(), "{body:?} was taken as an answer");
        }
        // A connection closed without a word.
        let server = TestServer::start(|_, _| Respond::Close);
        assert!(
            component(&server, 64)
                .embed(&["a text"], EmbedUse::Point)
                .is_err()
        );
    }

    #[test]
    fn r6_1_server_3_a_refused_connection_is_a_failure() {
        // A port of this machine on which nothing listens: one the system
        // has just assigned and the test has given back.
        let address = {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a port on this machine");
            let port = listener.local_addr().expect("an address").port();
            format!("http://127.0.0.1:{port}/v1/embeddings")
        };
        let component = ServerComponent::with_dimensions(
            &address,
            "test-model",
            None,
            3,
            limits(64, 5_000, 5_000),
        );
        let started = Instant::now();
        let failure = component
            .embed(&["a text"], EmbedUse::Point)
            .expect_err("nothing listens there");
        assert!(failure.message.contains(&address), "{failure}");
        assert!(started.elapsed() < Duration::from_secs(20));
        // Nor can a server that is not there be installed.
        assert!(
            ServerComponent::install(&address, "test-model", None, limits(64, 5_000, 5_000))
                .is_err()
        );
    }

    #[test]
    fn r6_1_server_3_an_address_that_is_no_address_is_a_failure() {
        for address in ["", "not an address", "http://", "ftp://127.0.0.1/x"] {
            let component = ServerComponent::with_dimensions(
                address,
                "test-model",
                None,
                3,
                limits(64, 2_000, 2_000),
            );
            assert!(
                component.embed(&["a text"], EmbedUse::Point).is_err(),
                "{address:?}"
            );
        }
    }

    #[test]
    fn r6_1_2_no_address_but_the_configured_one_is_contacted() {
        // The configured server sends the client on to another address. The
        // client does not go: the other server sees nothing.
        let other = TestServer::answering(plain_vector);
        let target = other.address().to_owned();
        for status in [301_u16, 302, 307, 308] {
            let location = format!("Location: {target}");
            let server =
                TestServer::start(move |_, _| Respond::Headers(status, vec![location.clone()]));
            assert!(
                component(&server, 64)
                    .embed(&["a text"], EmbedUse::Point)
                    .is_err(),
                "{status}"
            );
            assert_eq!(server.seen().len(), 1);
        }
        assert!(other.seen().is_empty());
    }

    #[test]
    fn r6_1_server_4_the_component_id_is_the_address_the_model_name_and_the_vector_length() {
        let id = server_component_id("http://127.0.0.1:9/v1/embeddings", "a-model", 384);
        assert_eq!(
            id.as_str(),
            "server:[\"http://127.0.0.1:9/v1/embeddings\",\"a-model\",384]"
        );
        assert_eq!(
            server_id_parts(&id),
            Some((
                "http://127.0.0.1:9/v1/embeddings".to_owned(),
                "a-model".to_owned(),
                384
            ))
        );
        // Each of the three changes it.
        assert_ne!(
            id,
            server_component_id("http://127.0.0.1:10/v1/embeddings", "a-model", 384)
        );
        assert_ne!(
            id,
            server_component_id("http://127.0.0.1:9/v1/embeddings", "b-model", 384)
        );
        assert_ne!(
            id,
            server_component_id("http://127.0.0.1:9/v1/embeddings", "a-model", 768)
        );
        // Names that hold the marks of the id cannot be mistaken for one
        // another.
        assert_ne!(
            server_component_id("a\",\"b", "c", 1),
            server_component_id("a", "b\",\"c", 1)
        );
        assert_eq!(
            server_id_parts(&server_component_id("a\",\"b", "c", 1)),
            Some(("a\",\"b".to_owned(), "c".to_owned(), 1))
        );
        // The id of the built-in table is not the id of a server.
        assert_eq!(
            server_id_parts(&ComponentId::from(crate::builtin::BUILTIN_TABLE_HASH)),
            None
        );
        assert_eq!(server_id_parts(&ComponentId::from("server:nonsense")), None);
        // The component carries that id and that length.
        let component = ServerComponent::with_dimensions(
            "http://127.0.0.1:9/v1/embeddings",
            "a-model",
            None,
            384,
            ServerLimits::default(),
        );
        assert_eq!(component.id(), Some(id));
        assert_eq!(component.dimensions(), 384);
        assert_eq!(component.address(), "http://127.0.0.1:9/v1/embeddings");
        assert_eq!(component.model(), "a-model");
    }

    #[test]
    fn r6_1_server_4_the_vector_length_is_learned_from_the_server_at_install() {
        let server = TestServer::answering(|_| vec![0.5, 0.5, 0.5, 0.5, 0.5]);
        let component = ServerComponent::install_with(
            server.address(),
            "test-model",
            Some("MEM_TEST_EMBED_KEY"),
            limits(64, 10_000, 20_000),
            test_key_source,
        )
        .expect("the server answers");
        assert_eq!(component.dimensions(), 5);
        assert_eq!(
            component.id(),
            Some(server_component_id(server.address(), "test-model", 5))
        );
        // One text was sent to learn it, with the key.
        let seen = server.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].input().len(), 1);
        assert_eq!(
            seen[0].header("authorization"),
            Some(format!("Bearer {TEST_KEY}").as_str())
        );
        // A server that gives vectors with no numbers cannot be installed.
        let empty = TestServer::answering(|_| Vec::new());
        assert!(
            ServerComponent::install(
                empty.address(),
                "test-model",
                None,
                limits(64, 10_000, 20_000)
            )
            .is_err()
        );
    }

    #[test]
    fn r6_5_2_a_failure_fails_one_call_and_the_next_call_is_tried_afresh() {
        // The server is down for the first call and back for the second.
        let server = TestServer::start(|seen, before| {
            if before == 0 {
                Respond::Json(503, String::new())
            } else {
                Respond::Json(200, answer_for(&seen.input(), plain_vector))
            }
        });
        let component = component(&server, 64);
        assert!(component.embed(&["a text"], EmbedUse::Point).is_err());
        let vectors = component
            .embed(&["a text"], EmbedUse::Point)
            .expect("the server is back");
        assert!(vectors[0].is_some());
        // A failure part-way through a call of several batches gives no
        // vectors at all for that call: the point runs as with none.
        let server = TestServer::start(|seen, before| {
            if before == 1 {
                Respond::Json(500, String::new())
            } else {
                Respond::Json(200, answer_for(&seen.input(), plain_vector))
            }
        });
        let component = self::component(&server, 1);
        assert!(
            component
                .embed(&["one", "two", "three"], EmbedUse::Bulk)
                .is_err()
        );
        assert_eq!(server.seen().len(), 2, "the call stops at the failure");
    }

    #[test]
    fn r6_1_a_vector_with_no_direction_is_missing() {
        let server = TestServer::answering(|text| {
            if text == "nothing" {
                vec![0.0, 0.0, 0.0]
            } else {
                plain_vector(text)
            }
        });
        let vectors = component(&server, 64)
            .embed(&["something", "nothing"], EmbedUse::Point)
            .expect("the server answers");
        assert!(vectors[0].is_some());
        assert_eq!(vectors[1], None);
    }

    /// A calibration file of five pairs whose sentences the plain vectors
    /// tell apart.
    fn probe_file() -> CalibrationFile {
        CalibrationFile::parse(
            "a\tab\nbcd\tbcde\ncdefg\tcdefgh\ndefghij\tdefghijk\nefghijklm\tefghijklmn\n",
        )
        .expect("five pairs")
    }

    fn probe_values() -> CalibrationValues {
        // The plain vectors are only told apart a little: enough for a
        // check of identity, which is all these tests calibrate for.
        CalibrationValues {
            cal_pct: 60.0,
            cal_min_gap: 1e-9,
        }
    }

    #[test]
    fn r6_1_server_5_the_same_server_answers_the_stored_sentences_as_before() {
        let server = TestServer::answering(plain_vector);
        let component = component(&server, 64);
        let file = probe_file();
        let calibration =
            calibrate(&component, &file, probe_values(), true).expect("a calibration");
        assert_eq!(calibration.probes.len(), 8);
        let before = server.seen().len();
        assert_eq!(
            check_probes(&component, &calibration, &file, EmbedUse::Bulk),
            ProbeOutcome::Same
        );
        // The first eight sentences were asked for again, and only those.
        let asked = server.seen()[before..]
            .iter()
            .flat_map(Seen::input)
            .collect::<Vec<_>>();
        assert_eq!(asked, file.probe_sentences());
    }

    #[test]
    fn r6_1_server_5_a_cosine_below_0_999_to_a_stored_vector_is_a_change_of_component() {
        let file = probe_file();
        let server = TestServer::answering(plain_vector);
        let calibration =
            calibrate(&component(&server, 64), &file, probe_values(), true).expect("a calibration");
        // The same address and model name now answer with other vectors.
        let turned: fn(&str) -> Vec<f64> = |text| {
            let v = plain_vector(text);
            vec![-v[0], v[1], v[2]]
        };
        let changed = TestServer::answering(turned);
        let mut component = component(&changed, 64);
        component.id = calibration.component.clone();
        match check_probes(&component, &calibration, &file, EmbedUse::Bulk) {
            ProbeOutcome::Changed { sentence, cosine } => {
                assert_eq!(sentence, 1);
                assert!(cosine.expect("comparable") < 0.999);
            }
            other => panic!("expected a change, got {other:?}"),
        }
        // A turn too small to matter is not a change: 0.9995 is above the
        // line, 0.998 is below it.
        let stored = MeaningVector {
            by: ComponentId::from("probe"),
            values: vec![1.0, 0.0],
        };
        let one_probe = Calibration {
            component: ComponentId::from("probe"),
            c0: 0.0,
            c1: 1.0,
            file_hash: file.hash().clone(),
            probes: vec![stored],
        };
        let at = |cos: f32| Scripted {
            id: "probe",
            dimensions: 2,
            vector: move |_: &str| Some(vec![cos, (1.0 - cos * cos).sqrt()]),
        };
        assert_eq!(
            check_probes(&at(0.9995), &one_probe, &file, EmbedUse::Point),
            ProbeOutcome::Same
        );
        assert!(matches!(
            check_probes(&at(0.998), &one_probe, &file, EmbedUse::Point),
            ProbeOutcome::Changed { sentence: 1, .. }
        ));
        // A component with another id is another component, whatever it
        // answers.
        let other = Scripted {
            id: "another",
            dimensions: 2,
            vector: |_: &str| Some(vec![1.0, 0.0]),
        };
        assert!(matches!(
            check_probes(&other, &one_probe, &file, EmbedUse::Point),
            ProbeOutcome::Changed { cosine: None, .. }
        ));
        // A stored sentence that now has no vector is a change too.
        let silent = Scripted {
            id: "probe",
            dimensions: 2,
            vector: |_: &str| None,
        };
        assert!(matches!(
            check_probes(&silent, &one_probe, &file, EmbedUse::Point),
            ProbeOutcome::Changed { cosine: None, .. }
        ));
    }

    #[test]
    fn r6_1_server_5_a_server_that_does_not_answer_the_check_has_failed_not_changed() {
        let file = probe_file();
        let server = TestServer::answering(plain_vector);
        let calibration =
            calibrate(&component(&server, 64), &file, probe_values(), true).expect("a calibration");
        let down = TestServer::start(|_, _| Respond::Json(503, String::new()));
        let mut component = component(&down, 64);
        component.id = calibration.component.clone();
        assert!(matches!(
            check_probes(&component, &calibration, &file, EmbedUse::Point),
            ProbeOutcome::Failed(_)
        ));
        // With no vectors stored (the built-in table) there is nothing to
        // ask, and nothing is asked.
        let none_stored = Calibration {
            probes: Vec::new(),
            ..calibration
        };
        let before = down.seen().len();
        assert_eq!(
            check_probes(&component, &none_stored, &file, EmbedUse::Point),
            ProbeOutcome::Same
        );
        assert_eq!(down.seen().len(), before);
    }
}
