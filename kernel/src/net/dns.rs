//! A small, bounded DNS client codec: A-record queries over UDP.
//!
//! Only what a resolver needs is implemented: one question, A records, CNAME
//! chains skipped correctly, and strict bounds checking. Every length and
//! offset that comes from the network is validated before it is used, so a
//! malformed response is an error, never a panic or an out-of-bounds read.

pub const MAX_NAME: usize = 253;
pub const MAX_PACKET: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DnsError {
    /// The query or response is structurally invalid.
    Malformed,
    /// The packet belongs to another query.
    WrongId,
    /// The packet carries the right id but answers a different question.
    WrongName,
    /// The server reported a non-success result code.
    Server(u8),
    /// The response has no A record.
    NoAnswer,
}

/// Time to wait for a reply to one transmission before sending the query again.
pub const ATTEMPT_MS: u64 = 1_500;
/// Transmissions of one query (the first plus retries). Three attempts of 1.5 s fit inside the
/// 5 s the `RESOLVE` system call waits, so the caller sees this module's error, not its own timeout.
pub const ATTEMPTS: u8 = 3;

/// What an outstanding query should do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The current transmission is still within its time.
    Wait,
    /// Send the same query again.
    Resend,
    /// Every attempt timed out.
    GiveUp,
}

/// Decides the next step from how many times the query was sent and how long ago the latest send was.
pub fn next_step(sent: u8, since_last_send_ms: u64) -> Step {
    if since_last_send_ms < ATTEMPT_MS {
        Step::Wait
    } else if sent < ATTEMPTS {
        Step::Resend
    } else {
        Step::GiveUp
    }
}

/// How one received datagram is treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The answer to the outstanding query.
    Answer(Answer),
    /// Not a reply to this query (another query's id): ignored, the wait continues. A stray or
    /// forged packet must not be able to end a lookup.
    Ignore,
    /// The server answered this query, but with an error or an unusable packet.
    Fail(DnsError),
}

/// Classifies a datagram that arrived from the configured server for query `query_id`.
#[cfg(test)]
pub fn classify(query_id: u16, bytes: &[u8]) -> Reply {
    classify_for(query_id, None, bytes)
}

/// Classifies a datagram while also checking that it answers `query_name`.
///
/// A datagram with another id or another question is ignored rather than treated as a
/// failure: it cannot belong to the outstanding lookup, so a stray or forged packet must not
/// end that lookup early.
pub fn classify_for(query_id: u16, query_name: Option<&str>, bytes: &[u8]) -> Reply {
    match parse_response_for(query_id, query_name, bytes) {
        Ok(answer) => Reply::Answer(answer),
        Err(DnsError::WrongId | DnsError::WrongName) => Reply::Ignore,
        Err(error) => Reply::Fail(error),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub address: [u8; 4],
    pub ttl: u32,
}

/// Encodes a query for `name`'s IPv4 address. Returns the packet length.
pub fn build_query(id: u16, name: &str, out: &mut [u8]) -> Option<usize> {
    if out.len() < 12 + 4 + 1 || name.is_empty() || name.len() > MAX_NAME {
        return None;
    }
    out[..12].fill(0);
    out[0..2].copy_from_slice(&id.to_be_bytes());
    out[2] = 0x01; // recursion desired
    out[4..6].copy_from_slice(&1u16.to_be_bytes()); // one question
    let mut position = 12;
    let mut length = 0;
    // A trailing root dot is the normal presentation form; it adds no labels.
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        length += label.len() + 1;
        if length + 1 > MAX_NAME || position + 1 + label.len() >= out.len() {
            return None;
        }
        out[position] = label.len() as u8;
        position += 1;
        out[position..position + label.len()].copy_from_slice(label.as_bytes());
        position += label.len();
    }
    if position + 5 > out.len() {
        return None;
    }
    out[position] = 0; // root
    position += 1;
    out[position..position + 2].copy_from_slice(&1u16.to_be_bytes()); // A
    out[position + 2..position + 4].copy_from_slice(&1u16.to_be_bytes()); // IN
    position += 4;
    Some(position)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Parses a response to query `query_id`, returning the first A record. The caller should use
/// [`parse_response_for`] whenever it knows the question it asked.
#[cfg(test)]
pub fn parse_response(query_id: u16, bytes: &[u8]) -> Result<Answer, DnsError> {
    parse_response_for(query_id, None, bytes)
}

/// A bounded, lower-cased wire-format name. DNS names are case-insensitive, and the labels and
/// root are separated by dots so two names can be compared byte-for-byte.
#[derive(Clone, Copy)]
struct Name {
    bytes: [u8; MAX_NAME + 1],
    len: usize,
}

impl Name {
    const fn empty() -> Self {
        Self { bytes: [0; MAX_NAME + 1], len: 0 }
    }

    fn push_label(&mut self, label: &[u8]) -> Option<()> {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if self.len != 0 {
            if self.len + 1 > MAX_NAME {
                return None;
            }
            self.bytes[self.len] = b'.';
            self.len += 1;
        }
        if self.len + label.len() > MAX_NAME {
            return None;
        }
        for &byte in label {
            self.bytes[self.len] = byte.to_ascii_lowercase();
            self.len += 1;
        }
        Some(())
    }
}

fn same_name(name: &Name, expected: &str) -> bool {
    let expected = expected.strip_suffix('.').unwrap_or(expected);
    expected.len() == name.len && name.bytes[..name.len].iter().copied().eq(expected.bytes().map(|byte| byte.to_ascii_lowercase()))
}

fn names_equal(left: &Name, right: &Name) -> bool {
    left.len == right.len && left.bytes[..left.len] == right.bytes[..right.len]
}

/// Reads a possibly compressed name, following pointers with a strict backward-only rule and a
/// jump bound. The returned offset is the byte after the name in the record that contained it.
fn read_name(bytes: &[u8], start: usize) -> Option<(Name, usize)> {
    let mut name = Name::empty();
    let mut position = start;
    let mut after = None;
    let mut jumps = 0usize;
    loop {
        let length = *bytes.get(position)?;
        position += 1;
        if length == 0 {
            return Some((name, after.unwrap_or(position)));
        }
        match length & 0xc0 {
            0xc0 => {
                let low = *bytes.get(position)?;
                let pointer = ((usize::from(length & 0x3f)) << 8) | usize::from(low);
                position += 1;
                // A pointer must point backwards, to a complete name or suffix. This rejects
                // forward pointers, self-references and the classic two-pointer loop.
                if pointer >= position {
                    return None;
                }
                after.get_or_insert(position);
                jumps += 1;
                if jumps > 32 {
                    return None;
                }
                position = pointer;
            }
            0x00 => {
                let length = usize::from(length);
                let label = bytes.get(position..position.checked_add(length)?)?;
                name.push_label(label)?;
                position = position.checked_add(length)?;
            }
            _ => return None,
        }
    }
}

/// Parses a response to query `query_id` and, when supplied, verifies that the question section
/// names the same question. Answer records are accepted only when their owner is the question or
/// the target of a preceding CNAME chain for it.
pub fn parse_response_for(query_id: u16, query_name: Option<&str>, bytes: &[u8]) -> Result<Answer, DnsError> {
    if bytes.len() < 12 {
        return Err(DnsError::Malformed);
    }
    if u16_at(bytes, 0) != Some(query_id) {
        return Err(DnsError::WrongId);
    }
    let flags = u16_at(bytes, 2).ok_or(DnsError::Malformed)?;
    if flags & 0x8000 == 0 {
        return Err(DnsError::Malformed); // not a response
    }
    if flags & 0x7800 != 0 {
        return Err(DnsError::Malformed); // not a standard query response
    }
    if flags & 0x000f != 0 {
        return Err(DnsError::Server((flags & 0x000f) as u8));
    }
    let questions = u16_at(bytes, 4).ok_or(DnsError::Malformed)?;
    let answers = u16_at(bytes, 6).ok_or(DnsError::Malformed)? as usize;
    // Every query this resolver sends has exactly one question. A response that does not echo it
    // cannot be matched safely, and accepting zero questions would let any A record in the packet
    // be treated as the answer.
    if questions != 1 {
        return Err(DnsError::Malformed);
    }
    let (question, mut position) = read_name(bytes, 12).ok_or(DnsError::Malformed)?;
    if let Some(expected) = query_name
        && !same_name(&question, expected)
    {
        return Err(DnsError::WrongName);
    }
    position = position.checked_add(4).ok_or(DnsError::Malformed)?;
    if position > bytes.len() {
        return Err(DnsError::Malformed);
    }
    let mut alias = question;
    for _ in 0..answers {
        let (owner, after_name) = read_name(bytes, position).ok_or(DnsError::Malformed)?;
        let kind = u16_at(bytes, after_name).ok_or(DnsError::Malformed)?;
        let class = u16_at(bytes, after_name + 2).ok_or(DnsError::Malformed)?;
        let ttl = u32_at(bytes, after_name + 4).ok_or(DnsError::Malformed)?;
        let length = u16_at(bytes, after_name + 8).ok_or(DnsError::Malformed)? as usize;
        let data = after_name + 10;
        let end = data.checked_add(length).ok_or(DnsError::Malformed)?;
        if end > bytes.len() {
            return Err(DnsError::Malformed);
        }
        if kind == 5 && class == 1 && names_equal(&owner, &alias) {
            let (target, target_end) = read_name(bytes, data).ok_or(DnsError::Malformed)?;
            // The CNAME rdata is exactly one name; trailing bytes mean a malformed record we must
            // not let a later A record reinterpret.
            if target_end != end {
                return Err(DnsError::Malformed);
            }
            alias = target;
        } else if kind == 1 && class == 1 && length == 4 && names_equal(&owner, &alias) {
            let mut address = [0u8; 4];
            address.copy_from_slice(&bytes[data..data + 4]);
            return Ok(Answer { address, ttl });
        }
        position = end;
    }
    Err(DnsError::NoAnswer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding_is_canonical() {
        let mut out = [0u8; MAX_PACKET];
        let len = build_query(0x1234, "example.com", &mut out).unwrap();
        assert_eq!(&out[..len], b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01");
        assert!(build_query(1, "bad..name", &mut out).is_none());
        assert!(build_query(1, "", &mut out).is_none());
        let long = "a".repeat(64);
        assert!(build_query(1, &long, &mut out).is_none());
    }

    #[test]
    fn response_parses_an_a_record_with_compression() {
        // Header, question, answer with a pointer to the question name.
        let packet: &[u8] = &[
            0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x07, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0x03,
            b'c', b'o', b'm', 0x00, 0x00, 0x01, 0x00, 0x01, 0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 93,
            184, 216, 34,
        ];
        assert_eq!(parse_response(0x1234, packet), Ok(Answer { address: [93, 184, 216, 34], ttl: 60 }));
        assert_eq!(parse_response(0x1235, packet), Err(DnsError::WrongId));
        assert_eq!(parse_response(0x1234, &packet[..20]), Err(DnsError::Malformed));
        assert_eq!(parse_response_for(0x1234, Some("example.com"), packet), Ok(Answer { address: [93, 184, 216, 34], ttl: 60 }));
        assert_eq!(parse_response_for(0x1234, Some("EXAMPLE.COM."), packet), Ok(Answer { address: [93, 184, 216, 34], ttl: 60 }));
        assert_eq!(parse_response_for(0x1234, Some("other.test"), packet), Err(DnsError::WrongName));
        // Truncated rdata.
        assert_eq!(parse_response(0x1234, &packet[..packet.len() - 1]), Err(DnsError::Malformed));
    }

    #[test]
    fn attempts_are_bounded_and_spaced() {
        assert_eq!(next_step(1, 0), Step::Wait);
        assert_eq!(next_step(1, ATTEMPT_MS - 1), Step::Wait);
        assert_eq!(next_step(1, ATTEMPT_MS), Step::Resend);
        assert_eq!(next_step(2, ATTEMPT_MS), Step::Resend);
        assert_eq!(next_step(ATTEMPTS, ATTEMPT_MS - 1), Step::Wait);
        assert_eq!(next_step(ATTEMPTS, ATTEMPT_MS), Step::GiveUp);
        // The whole schedule stays inside the system call's 5 s wait.
        assert!(u64::from(ATTEMPTS) * ATTEMPT_MS < 5_000);
    }

    #[test]
    fn a_reply_for_another_query_is_ignored_not_fatal() {
        let mut packet = [0u8; 12];
        packet[0..2].copy_from_slice(&9u16.to_be_bytes());
        packet[2..4].copy_from_slice(&0x8180u16.to_be_bytes());
        assert_eq!(classify(10, &packet), Reply::Ignore);
        // The same bytes for the right query are an error (no question), which does end the lookup.
        assert_eq!(classify(9, &packet), Reply::Fail(DnsError::Malformed));
        // A server error for the right query ends it too; a runt or a query-shaped packet is unusable.
        packet[2..4].copy_from_slice(&0x8183u16.to_be_bytes());
        assert_eq!(classify(9, &packet), Reply::Fail(DnsError::Server(3)));
        assert_eq!(classify(9, &packet[..5]), Reply::Fail(DnsError::Malformed));
        packet[2..4].copy_from_slice(&0x0100u16.to_be_bytes());
        assert_eq!(classify(9, &packet), Reply::Fail(DnsError::Malformed));
    }

    #[test]
    fn non_zero_result_codes_are_reported() {
        let mut packet = [0u8; 12];
        packet[0..2].copy_from_slice(&7u16.to_be_bytes());
        packet[2..4].copy_from_slice(&0x8183u16.to_be_bytes());
        assert_eq!(parse_response(7, &packet), Err(DnsError::Server(3)));
    }

    #[test]
    fn a_response_for_another_question_is_ignored() {
        // Question `example.com`, answer pointer to that question, but the caller asked for
        // `other.test`. The right transaction id alone must not make this a valid answer.
        let packet: &[u8] = &[
            0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x07, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0x03,
            b'c', b'o', b'm', 0x00, 0x00, 0x01, 0x00, 0x01, 0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 93,
            184, 216, 34,
        ];
        assert_eq!(classify_for(0x1234, Some("other.test"), packet), Reply::Ignore);
        assert_eq!(classify_for(0x1234, Some("example.com"), packet), Reply::Answer(Answer { address: [93, 184, 216, 34], ttl: 60 }));
    }

    #[test]
    fn an_unrelated_answer_owner_is_not_used() {
        // The answer owner is `x.test`, not the question, so it cannot answer it.
        let packet: &[u8] = &[
            0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x07, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0x03,
            b'c', b'o', b'm', 0x00, 0x00, 0x01, 0x00, 0x01, 0x01, b'x', 0x04, b't', b'e', b's', b't', 0x00, 0x00, 0x01, 0x00, 0x01, 0x00,
            0x00, 0x00, 0x3c, 0x00, 0x04, 93, 184, 216, 34,
        ];
        assert_eq!(parse_response_for(0x1234, Some("example.com"), packet), Err(DnsError::NoAnswer));
    }

    #[test]
    fn a_cname_chain_can_answer_the_question() {
        // Question example.com; CNAME example.com -> www.example.com; A www.example.com.
        let packet: &[u8] = &[
            0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x07, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0x03,
            b'c', b'o', b'm', 0x00, 0x00, 0x01, 0x00, 0x01, 0xc0, 0x0c, 0x00, 0x05, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x06, 0x03,
            b'w', b'w', b'w', 0xc0, 0x0c, 0xc0, 0x29, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 93, 184, 216, 34,
        ];
        assert_eq!(parse_response_for(0x1234, Some("example.com"), packet), Ok(Answer { address: [93, 184, 216, 34], ttl: 60 }));
    }

    #[test]
    fn a_name_pointer_chain_cannot_loop_forever() {
        // A question whose name starts with a pointer to itself. skip_name
        // stops at the pointer instead of following it, so parsing fails on
        // the missing question fields rather than looping.
        let mut packet = [0u8; 16];
        packet[0..2].copy_from_slice(&1u16.to_be_bytes());
        packet[2..4].copy_from_slice(&0x8180u16.to_be_bytes());
        packet[4..6].copy_from_slice(&1u16.to_be_bytes());
        packet[12] = 0xc0;
        packet[13] = 0x0c;
        assert_eq!(parse_response(1, &packet), Err(DnsError::Malformed));
    }

    #[test]
    fn mutated_responses_never_panic() {
        // The valid response from `response_parses_an_a_record_with_compression`.
        let packet: [u8; 45] = [
            0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x07, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0x03,
            b'c', b'o', b'm', 0x00, 0x00, 0x01, 0x00, 0x01, 0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 93,
            184, 216, 34,
        ];
        let mut state = 0xfeed_beefu32;
        for round in 0..4_000usize {
            let mut sample = packet;
            for _ in 0..1 + round % 8 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (state as usize) % sample.len();
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                sample[at] = (state >> 24) as u8;
            }
            let length = if round % 4 == 0 { (state as usize) % sample.len() } else { sample.len() };
            let _ = parse_response(0x1234, &sample[..length]);
            let _ = classify(0x1234, &sample[..length]);
        }
    }
}
