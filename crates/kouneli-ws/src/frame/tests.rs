use super::*;

const MASK: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];

/// A browser's frame: `first` byte, then a masked payload.
fn client(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let len = payload.len();
    if len < 126 {
        out.push(0x80 | u8::try_from(len).unwrap());
    } else if let Ok(len) = u16::try_from(len) {
        out.push(0x80 | 126);
        out.extend(len.to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend(u64::try_from(len).unwrap().to_be_bytes());
    }
    out.extend(MASK);
    out.extend(payload.iter().zip(MASK.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

/// The gateway's frame as a browser would send it: its own length, masked.
fn masked(sent: &[u8]) -> Vec<u8> {
    let at = if sent[1] & 0x7f == 126 { 4 } else { 2 };
    let mut out = sent[..at].to_vec();
    out[1] |= 0x80;
    out.extend(MASK);
    out.extend(
        sent[at..]
            .iter()
            .zip(MASK.iter().cycle())
            .map(|(b, m)| b ^ m),
    );
    out
}

fn read(bytes: &[u8]) -> Result<Option<Frame>, Fault> {
    read_frame(bytes).map(|read| read.map(|(frame, _)| frame))
}

/// A frame's first two bytes and an extended length, with no mask or data.
fn header(first: u8, second: u8, extended: &[u8]) -> Vec<u8> {
    let mut out = vec![first, second];
    out.extend(extended);
    out
}

#[test]
fn reads_a_packet_and_leaves_what_follows() {
    let mut bytes = client(0x82, b"packet");
    let len = bytes.len();
    bytes.extend(client(0x89, b""));
    let read = read_frame(&bytes).unwrap();
    assert_eq!(read, Some((Frame::Packet(b"packet".to_vec()), len)));
}

#[test]
fn reads_rfc_6455s_masked_pong() {
    let rfc = [
        0x8a, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
    ];
    assert_eq!(read(&rfc), Ok(Some(Frame::Pong(b"Hello".to_vec()))));
}

#[test]
fn waits_for_the_rest_of_a_frame() {
    for frame in [
        client(0x82, &[7; 125]),
        client(0x82, &[7; MTU]),
        client(0x89, b""),
    ] {
        for len in 0..frame.len() {
            assert_eq!(read(&frame[..len]), Ok(None), "{len} of {}", frame.len());
        }
        assert!(read(&frame).unwrap().is_some());
    }
}

#[test]
fn a_packet_up_to_the_mtu() {
    let frame = client(0x82, &[7; MTU]);
    assert_eq!(frame.len(), FRAME_MAX);
    assert_eq!(read(&frame), Ok(Some(Frame::Packet(vec![7; MTU]))));
    let frame = client(0x82, &[7; 126]);
    assert_eq!(read(&frame), Ok(Some(Frame::Packet(vec![7; 126]))));
}

#[test]
fn a_larger_packet_is_refused_from_its_length() {
    let over = u16::try_from(MTU + 1).unwrap().to_be_bytes();
    assert_eq!(read(&header(0x82, 0x80 | 126, &over)), Err(Fault::TooBig));
    let huge = (1_u64 << 40).to_be_bytes();
    assert_eq!(read(&header(0x82, 0x80 | 127, &huge)), Err(Fault::TooBig));
}

#[test]
fn a_length_not_in_its_shortest_form_is_refused() {
    assert_eq!(
        read(&header(0x82, 0x80 | 126, &[0, 125])),
        Err(Fault::Protocol)
    );
    let short = 0xffff_u64.to_be_bytes();
    assert_eq!(
        read(&header(0x82, 0x80 | 127, &short)),
        Err(Fault::Protocol)
    );
    let top = (1_u64 << 63).to_be_bytes();
    assert_eq!(read(&header(0x82, 0x80 | 127, &top)), Err(Fault::Protocol));
}

#[test]
fn an_unmasked_frame_is_refused() {
    assert_eq!(read(&[0x82, 0x01, 0x00]), Err(Fault::Protocol));
}

#[test]
fn reserved_bits_and_opcodes_are_refused() {
    for first in [0xc2, 0xa2, 0x92] {
        assert_eq!(
            read(&client(first, b"x")),
            Err(Fault::Protocol),
            "{first:#x}"
        );
    }
    for opcode in (3..=7).chain(0xb..=0xf) {
        assert_eq!(
            read(&client(0x80 | opcode, b"")),
            Err(Fault::Protocol),
            "{opcode:#x}"
        );
    }
}

#[test]
fn text_and_fragments_are_unsupported() {
    assert_eq!(read(&client(0x81, b"text")), Err(Fault::Unsupported));
    assert_eq!(read(&client(0x02, b"first")), Err(Fault::Unsupported));
}

#[test]
fn a_continuation_has_no_message_to_continue() {
    assert_eq!(read(&client(0x80, b"rest")), Err(Fault::Protocol));
    assert_eq!(read(&client(0x00, b"rest")), Err(Fault::Protocol));
}

#[test]
fn refusals_come_before_the_data() {
    assert_eq!(read(&[0x81, 0x80]), Err(Fault::Unsupported));
    assert_eq!(read(&[0x02, 0x80]), Err(Fault::Unsupported));
    assert_eq!(read(&[0x80, 0x80]), Err(Fault::Protocol));
    assert_eq!(read(&[0x89, 0xfe]), Err(Fault::Protocol));
    assert_eq!(read(&[0x82, 0xff, 0, 0]), Ok(None), "its length not yet in");
}

#[test]
fn control_frames_are_short_and_whole() {
    assert_eq!(
        read(&client(0x89, &[1; 125])),
        Ok(Some(Frame::Ping(vec![1; 125])))
    );
    assert_eq!(read(&client(0x89, &[1; 126])), Err(Fault::Protocol));
    assert_eq!(read(&client(0x09, b"")), Err(Fault::Protocol));
    assert_eq!(read(&client(0x0a, b"")), Err(Fault::Protocol));
    assert_eq!(read(&client(0x08, b"")), Err(Fault::Protocol));
}

#[test]
fn a_close_with_or_without_a_code() {
    assert_eq!(read(&client(0x88, b"")), Ok(Some(Frame::Close(None))));
    let mut payload = 1000_u16.to_be_bytes().to_vec();
    assert_eq!(
        read(&client(0x88, &payload)),
        Ok(Some(Frame::Close(Some(1000))))
    );
    payload.extend("done ✓".as_bytes());
    assert_eq!(
        read(&client(0x88, &payload)),
        Ok(Some(Frame::Close(Some(1000))))
    );
    assert_eq!(read(&client(0x88, &[0x03])), Err(Fault::Protocol));
}

#[test]
fn a_close_code_must_be_one_to_send() {
    for code in [1000, 1001, 1002, 1003, 1007, 1010, 1014, 3000, 4999] {
        let payload = u16::to_be_bytes(code);
        assert_eq!(
            read(&client(0x88, &payload)),
            Ok(Some(Frame::Close(Some(code))))
        );
    }
    for code in [0, 999, 1004, 1005, 1006, 1015, 2999, 5000, u16::MAX] {
        let payload = u16::to_be_bytes(code);
        assert_eq!(
            read(&client(0x88, &payload)),
            Err(Fault::Protocol),
            "{code}"
        );
    }
}

#[test]
fn a_close_reason_must_be_utf8() {
    let mut payload = 1000_u16.to_be_bytes().to_vec();
    payload.extend([0xff, 0xfe]);
    assert_eq!(read(&client(0x88, &payload)), Err(Fault::Encoding));
}

#[test]
fn the_gateways_frames_are_unmasked() {
    let hello = Frame::Packet(b"Hello".to_vec()).encode().unwrap();
    assert_eq!(hello, [0x82, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f]);
    let ping = Frame::Ping(b"Hello".to_vec()).encode().unwrap();
    assert_eq!(ping, [0x89, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f]);
    assert_eq!(Frame::Pong(Vec::new()).encode().unwrap(), [0x8a, 0x00]);
    assert_eq!(Frame::Close(None).encode().unwrap(), [0x88, 0x00]);
    let close = Frame::Close(Some(1009)).encode().unwrap();
    assert_eq!(close, [0x88, 0x02, 0x03, 0xf1]);
}

#[test]
fn a_long_packet_takes_a_two_byte_length() {
    let frame = Frame::Packet(vec![7; 125]).encode().unwrap();
    assert_eq!(frame[..2], [0x82, 125]);
    assert_eq!(frame.len(), 127);
    let frame = Frame::Packet(vec![7; 126]).encode().unwrap();
    assert_eq!(frame[..4], [0x82, 126, 0, 126]);
    assert_eq!(frame.len(), 130);
    let frame = Frame::Packet(vec![7; MTU]).encode().unwrap();
    assert_eq!(frame[..4], [0x82, 126, 0x01, 0xf4]);
}

#[test]
fn nothing_over_its_limit_is_sent() {
    assert_eq!(Frame::Packet(vec![7; MTU + 1]).encode(), None);
    assert!(Frame::Ping(vec![1; 125]).encode().is_some());
    assert_eq!(Frame::Ping(vec![1; 126]).encode(), None);
    assert_eq!(Frame::Pong(vec![1; 126]).encode(), None);
    assert_eq!(Frame::Close(Some(1005)).encode(), None);
}

#[test]
fn what_the_gateway_sends_a_browser_reads_back() {
    let frames = [
        Frame::Packet(vec![9; MTU]),
        Frame::Packet(vec![9; 126]),
        Frame::Packet(vec![9; 125]),
        Frame::Packet(Vec::new()),
        Frame::Ping(b"30 s".to_vec()),
        Frame::Pong(Vec::new()),
        Frame::Close(Some(1000)),
        Frame::Close(None),
    ];
    for frame in frames {
        let sent = frame.encode().unwrap();
        let len = sent.len() + 4;
        assert_eq!(read_frame(&masked(&sent)), Ok(Some((frame, len))));
    }
}

#[test]
fn each_fault_has_its_close_code() {
    assert_eq!(Fault::Protocol.code(), 1002);
    assert_eq!(Fault::Unsupported.code(), 1003);
    assert_eq!(Fault::Encoding.code(), 1007);
    assert_eq!(Fault::TooBig.code(), 1009);
}
