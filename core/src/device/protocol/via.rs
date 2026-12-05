//! Protocol codec for the 6522 VIA peripheral interface.
//!
//! This module provides encoders and decoders for the protocol used to communicate between
//! a peripheral and the 6522 VIA device over a [transport](crate::transport).
//! The VIA device supports multiple concurrent peripheral attachments via distinct transport
//! connections. Just as is the case with real hardware, care must be taken to ensure that
//! connected peripherals don't interfere with each other.
//!
//! When a peripheral connects to the VIA transport endpoint, the current state of the VIA
//! is immediately sent to the peripheral. Subsequently, when any connected peripheral changes the
//! state of the VIA, every peripheral is informed of the change.
//!
//! Two protocol message encodings are supported; ASCII and Binary. The ASCII protocol is useful
//! for interactive sessions using a terminal or socket utility program, for the purpose of
//! education or debugging, as well as for use in simple scripting scenarios. The binary protocol
//! is compact and efficient, and is the best choice when creating peripheral implementations.
//!
//! Unrecognized peripheral input is silently ignored by the VIA.
//!
//! ## Message Types and Functions
//!
//! Six messages types are defined for the protocol:
//! 1. **Port State** - sent by the VIA to convey the current state of Port A or B; may also be sent
//!    by a peripheral to configure the state of all pins of the subject port.
//! 2. **Ctrl State** - sent by the VIA to convey the current state of the control pins for Port A
//!    or B; may also be sent by a peripheral to configure the state of both control pins for the
//!    subject port.
//! 3. **Reset Port** - sent by a peripheral to reset any combination of bits in the specified
//!    port. The VIA sends this message to convey bit-level state changes, as needed. The message
//!    includes a mask byte that identifies (with ones in the corresponding bit positions) the bits
//!    to be reset.
//! 4. **Set Port** - sent by a peripheral to set any combination of bits in the specified
//!    port. The VIA sends this message to convey bit-level state changes, as needed. The message
//!    includes a mask byte that identifies (with ones in the corresponding bit positions) the bits
//!    to be set.
//! 5. **Reset Ctrl** - sent by a peripheral to reset either control pin (`Cx1` or `Cx2`) for
//!    the specified port. The VIA sends this message to convey changes in individual control
//!    signals. The ASCII protocol message specifies the pin to reset; the binary
//!    protocol specifies a mask that identifies (with ones in the corresponding bit positions)
//!    the control bits to reset.
//! 6. **Set Ctrl** - sent by a peripheral to set either control pin (`Cx1` or `Cx2`) for
//!    the specified port. The VIA sends this message to convey changes in individual control
//!    signals.  The ASCII protocol message specifies the pin to reset; the binary
//!    protocol specifies a mask that identifies (with ones in the corresponding bit positions)
//!    the control bits to set.
//!
//! ## ASCII Protocol
//!
//! The ASCII protocol consists of short strings of printable ASCII characters. A receiver MUST
//! discard non-printable ASCII control characters (`0x00..0x1F`, `0x7F`), spaces (`0x20`), and
//! any input byte with the high-order bit set. A receiver MUST NOT distinguish upper case and
//! lower case letters.
//!
//! As an aid to human readability, distinct messages are separated by a single space character
//! when sent by the VIA. When more than 72 characters of messages and spaces have been sent by
//! the VIA, it will output a canonical ASCII CR (`0xD`) LF (`0xA`) sequence.
//!
//! | Message Type | Format | Example | Description                       |
//! |--------------|--------|---------|-----------------------------------|
//! | Port State   | `pxx`  | `A55`   | Port A state is `0x55`            |
//! | Ctrl State   | `Cpuv` | `CB10`  | Port B CB1 is high and CB2 is low |
//! | Reset Port   | `Rpxx` | `RBF0`  | Reset port B bits 4 through 7     |
//! | Set Port     | `Spxx` | `SA03`  | Set port A bits 0 and 1           |
//! | Reset Ctrl   | `RCpu` | `RCA2`  | Reset ctrl CA2 (low)              |
//! | Set Ctrl     | `SCpu` | `SCB1`  | Set ctrl CB1 (high)               |
//!
//! - _p_ is a port identifier `A` or `B`
//! - _u_ is a control pin identifier `1` or `2`
//! - _v_ is a bit state `0` or `1`
//! - _x_ is an ASCII hexadecimal digit `0`..`F`
//!
//! ## Binary Protocol
//!
//! Each message in the binary protocol starts with a byte whose high order bit is set. The upper
//! four bits of this byte are used to distinguish the message type, while the lower four bits
//! are used for message parameters. **Port State**, **Reset Port**, and **Set Port** messages are
//! followed by an additional data byte.
//!
//! | Message Type | Format                | Example               | Description                         |
//! |--------------|-----------------------|-----------------------|-------------------------------------|
//! | Port State   | `10000p00` `bbbbbbbb` | `10000110` `01010101` | Port B state: PB=0x55               |
//! | Ctrl State   | `10010puv`            | `10010001`            | Port A control state: CA1=0 CA2=1   |
//! | Reset Port   | `10100pyz` `bbbbbbbb` | `10100000` `00000011` | Reset PA bits 0 and 1               |
//! | Set Port     | `10110pyz` `bbbbbbbb` | `10110110` `11110000` | Set CB1 and PB bits 4 through 7     |
//! | Reset Ctrl   | `11000pyz`            | `11000101`            | Reset CB2                           |
//! | Set Ctrl     | `11010pyz`            | `11010011`            | Set CA1 and CA2                     |
//!
//! - _b_ is an arbitrary bit, `0` or `1`
//! - _p_ identifies the port; `0` for port A, `1` for port B
//! - _u_ and _v_ are the states of control pins `Cp1` and `Cp2` (respectively); `0` or `1`
//! - _y_ and _z_ are mask bits that identify whether controls pins `Cp1` and `Cp2` (respectively)
//!   are affected by a reset or set operation; `0` or `1`
//!
//! ## Exclusive Protocol
//!
//! The exclusive protocol is the binary protocol for a single peripheral, connected over a
//! `pipe:` transport, with a session and a byte-level shift register exchange. It uses the
//! binary messages above unchanged, plus these, in the two type nibbles the binary protocol
//! leaves free:
//!
//! | Message Type             | Direction    | Format                | Reply                    |
//! |--------------------------|--------------|-----------------------|--------------------------|
//! | Hello                    | peer → VIA   | `11110001`            | the VIA's state          |
//! | Goodbye                  | peer → VIA   | `11110000`            | none                     |
//! | Shift Out                | VIA → peer   | `11100000` `bbbbbbbb` | exactly one Shift Reply  |
//! | Shift In                 | VIA → peer   | `11100001`            | exactly one Shift Reply  |
//! | Shift Out (free-running) | VIA → peer   | `11100010` `bbbbbbbb` | none                     |
//! | Shift Reply (driven)     | peer → VIA   | `11101000` `bbbbbbbb` | —                        |
//! | Shift Reply (not driven) | peer → VIA   | `11101001`            | —                        |
//!
//! - **Hello** starts a session (or restarts one); the VIA answers with its port and control
//!   state, and sends nothing to the peer before the first Hello.
//! - **Goodbye** ends the session.
//! - **Shift Out** carries the byte the VIA shifts out; **Shift In** asks the peer for a byte.
//!   The peer answers each with one **Shift Reply**: driven, with the byte it put on the data
//!   line, or not driven.
//! - **Shift Out (free-running)** carries one rotation of the shift register's free-running
//!   mode, and takes no reply.
//!
//! The exclusive decoder decodes only the peer → VIA messages; like the binary decoder, it
//! ignores type bytes it doesn't know, including VIA → peer messages arriving from the peer.
//! The binary decoder ignores all of the messages in this table.

use super::{ProtocolMessageDecoder, ProtocolMessageEncoder, ProtocolMessageEncoding};
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};
use std::str::FromStr;

/// The VIA's peer protocol: one of the two multipoint encodings, or the exclusive protocol.
///
/// The MC6840 shares [`ProtocolMessageEncoding`] and must not accept `exclusive`, so the VIA has
/// its own enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ViaProtocol {
    /// The ASCII protocol, for any number of peers over a multipoint transport.
    #[default]
    Ascii,
    /// The binary protocol, for any number of peers over a multipoint transport.
    Binary,
    /// The exclusive protocol, for one peer over a `pipe:` transport.
    Exclusive,
}

impl ViaProtocol {
    /// The multipoint encoding this protocol uses, or `None` for [`Exclusive`](Self::Exclusive).
    pub fn multipoint_encoding(self) -> Option<ProtocolMessageEncoding> {
        match self {
            ViaProtocol::Ascii => Some(ProtocolMessageEncoding::Ascii),
            ViaProtocol::Binary => Some(ProtocolMessageEncoding::Binary),
            ViaProtocol::Exclusive => None,
        }
    }
}

impl From<ProtocolMessageEncoding> for ViaProtocol {
    fn from(encoding: ProtocolMessageEncoding) -> Self {
        match encoding {
            ProtocolMessageEncoding::Ascii => ViaProtocol::Ascii,
            ProtocolMessageEncoding::Binary => ViaProtocol::Binary,
        }
    }
}

impl Display for ViaProtocol {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            ViaProtocol::Ascii => write!(f, "ascii"),
            ViaProtocol::Binary => write!(f, "binary"),
            ViaProtocol::Exclusive => write!(f, "exclusive"),
        }
    }
}

impl FromStr for ViaProtocol {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "ascii" => Ok(ViaProtocol::Ascii),
            "binary" => Ok(ViaProtocol::Binary),
            "exclusive" => Ok(ViaProtocol::Exclusive),
            _ => Err(format!(
                "Invalid VIA protocol '{s}'; try '{}', '{}' or '{}'",
                ViaProtocol::Ascii,
                ViaProtocol::Binary,
                ViaProtocol::Exclusive
            )),
        }
    }
}

impl TryFrom<String> for ViaProtocol {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<ViaProtocol> for String {
    fn from(v: ViaProtocol) -> Self {
        v.to_string()
    }
}

const VIA_CTRL1_MASK: u8 = 0b00000010;
const VIA_CTRL2_MASK: u8 = 0b00000001;
const VIA_PORT_MASK: u8 = 0b00000100;
const VIA_TYPE_MASK: u8 = 0b11110000;
const VIA_TYPE_PORT_STATE: u8 = 0b10000000;
const VIA_TYPE_CTRL_STATE: u8 = 0b10010000;
const VIA_TYPE_RESET_PORT: u8 = 0b10100000;
const VIA_TYPE_SET_PORT: u8 = 0b10110000;
const VIA_TYPE_RESET_CTRL: u8 = 0b11000000;
const VIA_TYPE_SET_CTRL: u8 = 0b11010000;
const VIA_TYPE_SHIFT: u8 = 0b11100000;
const VIA_TYPE_SESSION: u8 = 0b11110000;
const VIA_SHIFT_OUT: u8 = VIA_TYPE_SHIFT;
const VIA_SHIFT_IN: u8 = VIA_TYPE_SHIFT | 0b0001;
const VIA_SHIFT_OUT_FREE: u8 = VIA_TYPE_SHIFT | 0b0010;
const VIA_SHIFT_REPLY_DRIVEN: u8 = VIA_TYPE_SHIFT | 0b1000;
const VIA_SHIFT_REPLY_NOT_DRIVEN: u8 = VIA_TYPE_SHIFT | 0b1001;
const VIA_GOODBYE: u8 = VIA_TYPE_SESSION;
const VIA_HELLO: u8 = VIA_TYPE_SESSION | 0b0001;

/// A decoded VIA protocol message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViaProtocolMessage {
    /// Conveys the state of a port.
    PortState {
        /// Port identifier: `'A'` or `'B'`
        port: u8,
        /// 8-bit state of the port
        port_state: u8,
    },
    /// Conveys the state of the control pins for a port.
    CtrlState {
        /// Port identifier: `'A'` or `'B'`
        port: u8,
        /// State of control pin 1
        c1_state: bool,
        /// State of control pin 2
        c2_state: bool,
    },
    /// Resets data and/or control pins for a port
    ResetPort {
        /// Port identifier: `'A'` or `'B'`
        port: u8,
        /// Mask to apply to the port state
        port_mask: u8,
        /// True to reset control pin 1
        reset_c1: bool,
        /// True to reset to control pin 2
        reset_c2: bool,
    },
    /// Sets data and/or control pins for a port
    SetPort {
        /// Port identifier: `'A'` or `'B'`
        port: u8,
        /// Mask to apply to the port state
        port_mask: u8,
        /// True to set control pin 1
        set_c1: bool,
        /// True to set control pin 2
        set_c2: bool,
    },
    /// Resets control pins for a port
    ResetCtrl {
        /// Port identifier: `'A'` or `'B'`
        port: u8,
        /// True to reset control pin 1
        reset_c1: bool,
        /// True to reset to control pin 2
        reset_c2: bool,
    },
    /// Sets control pins for a port
    SetCtrl {
        /// Port identifier: `'A'` or `'B'`
        port: u8,
        /// True to set control pin 1
        set_c1: bool,
        /// True to set control pin 2
        set_c2: bool,
    },
    /// Starts (or restarts) an exclusive peer's session; sent by the peer.
    Hello,
    /// Ends an exclusive peer's session; sent by the peer.
    Goodbye,
    /// Shifts a byte out to an exclusive peer, which answers with one [`ShiftReply`](Self::ShiftReply).
    ShiftOut {
        /// The byte shifted out
        data: u8,
    },
    /// Asks an exclusive peer for a byte to shift in; the peer answers with one
    /// [`ShiftReply`](Self::ShiftReply).
    ShiftIn,
    /// Shifts a byte out to an exclusive peer in free-running mode; takes no reply.
    ShiftOutFree {
        /// The byte shifted out
        data: u8,
    },
    /// An exclusive peer's answer to a [`ShiftOut`](Self::ShiftOut) or [`ShiftIn`](Self::ShiftIn).
    ShiftReply {
        /// The byte the peer drove onto the data line, or `None` if it drove nothing.
        data: Option<u8>,
    },
}

/// Creates a new encoder for protocol format `encoding`.
pub fn new_encoder(
    encoding: ProtocolMessageEncoding,
) -> Box<dyn ProtocolMessageEncoder<ViaProtocolMessage>> {
    match encoding {
        ProtocolMessageEncoding::Ascii => Box::new(ViaAsciiProtocolEncoder::new()),
        ProtocolMessageEncoding::Binary => Box::new(ViaBinaryProtocolEncoder::new()),
    }
}

/// Creates a new decoder for protocol format `encoding`.
pub fn new_decoder(
    encoding: ProtocolMessageEncoding,
) -> Box<dyn ProtocolMessageDecoder<ViaProtocolMessage>> {
    match encoding {
        ProtocolMessageEncoding::Ascii => Box::new(ViaAsciiProtocolDecoder::new()),
        ProtocolMessageEncoding::Binary => Box::new(ViaBinaryProtocolDecoder::new()),
    }
}

/// Creates a new encoder for the exclusive protocol.
pub fn new_exclusive_encoder() -> Box<dyn ProtocolMessageEncoder<ViaProtocolMessage>> {
    Box::new(ViaBinaryProtocolEncoder::new())
}

/// Creates a new decoder for the exclusive protocol.
pub fn new_exclusive_decoder() -> Box<dyn ProtocolMessageDecoder<ViaProtocolMessage>> {
    Box::new(ViaBinaryProtocolDecoder::new_exclusive())
}

/// Encodes [`ViaProtocolMessage`] values into ASCII format for transmission.
///
/// A space is inserted between messages as a human readability aid.
pub struct ViaAsciiProtocolEncoder {
    /// Whether at least one message has been encoded (used to insert inter-message spaces).
    line_length: u8,
}

impl Default for ViaAsciiProtocolEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl ProtocolMessageEncoder<ViaProtocolMessage> for ViaAsciiProtocolEncoder {
    /// Encodes `message` and appends the resulting bytes to `out`.
    ///
    /// In ASCII mode a space separator is prepended before every message after the first.
    fn encode(&mut self, message: &ViaProtocolMessage, out: &mut Vec<u8>) {
        self.encode_ascii(message, out);
    }
}

impl ViaAsciiProtocolEncoder {
    /// Creates a new encoder in ASCII mode.
    pub fn new() -> Self {
        Self { line_length: 0 }
    }

    fn encode_ascii(&mut self, message: &ViaProtocolMessage, out: &mut Vec<u8>) {
        match message {
            ViaProtocolMessage::PortState { port, port_state } => {
                self.encode_ascii_port_state(*port, *port_state, out);
            }
            ViaProtocolMessage::CtrlState {
                port,
                c1_state,
                c2_state,
            } => {
                self.encode_ascii_ctrl_state(*port, *c1_state, *c2_state, out);
            }
            ViaProtocolMessage::ResetPort {
                port,
                port_mask,
                reset_c1,
                reset_c2,
            } => {
                self.encode_ascii_port_change(b'R', *port, *port_mask, out);
                self.encode_ascii_port_ctrl_change(b'R', *port, *reset_c1, *reset_c2, out);
            }
            ViaProtocolMessage::SetPort {
                port,
                port_mask,
                set_c1,
                set_c2,
            } => {
                self.encode_ascii_port_change(b'S', *port, *port_mask, out);
                self.encode_ascii_port_ctrl_change(b'S', *port, *set_c1, *set_c2, out);
            }
            ViaProtocolMessage::ResetCtrl {
                port,
                reset_c1,
                reset_c2,
            } => {
                self.encode_ascii_port_ctrl_change(b'R', *port, *reset_c1, *reset_c2, out);
            }
            ViaProtocolMessage::SetCtrl {
                port,
                set_c1,
                set_c2,
            } => {
                self.encode_ascii_port_ctrl_change(b'S', *port, *set_c1, *set_c2, out);
            }
            ViaProtocolMessage::Hello
            | ViaProtocolMessage::Goodbye
            | ViaProtocolMessage::ShiftOut { .. }
            | ViaProtocolMessage::ShiftIn
            | ViaProtocolMessage::ShiftOutFree { .. }
            | ViaProtocolMessage::ShiftReply { .. } => {
                // Only an exclusive VIA creates these, and it uses the binary encoding.
                debug_assert!(false, "exclusive message {message:?} sent to an ASCII peer");
            }
        }
    }

    fn encode_ascii_port_state(&mut self, port: u8, port_state: u8, out: &mut Vec<u8>) {
        self.encode_ascii_prefix(port, out);
        self.encode_ascii_byte(port_state, out);
        self.encode_ascii_space(out);
    }

    fn encode_ascii_port_change(&mut self, which: u8, port: u8, port_mask: u8, out: &mut Vec<u8>) {
        self.encode_ascii_prefix(which, out);
        self.encode_ascii_char(port, out);
        self.encode_ascii_byte(port_mask, out);
        self.encode_ascii_space(out);
    }

    fn encode_ascii_port_ctrl_change(
        &mut self,
        which: u8,
        port: u8,
        change_c1: bool,
        change_c2: bool,
        out: &mut Vec<u8>,
    ) {
        if change_c1 {
            self.encode_ascii_ctrl_change(which, port, b'1', out);
        }
        if change_c2 {
            self.encode_ascii_ctrl_change(which, port, b'2', out);
        }
    }

    fn encode_ascii_ctrl_change(&mut self, which: u8, port: u8, pin: u8, out: &mut Vec<u8>) {
        self.encode_ascii_prefix(which, out);
        self.encode_ascii_char(b'C', out);
        self.encode_ascii_char(port, out);
        self.encode_ascii_char(pin, out);
        self.encode_ascii_space(out);
    }

    fn encode_ascii_ctrl_state(
        &mut self,
        port: u8,
        c1_state: bool,
        c2_state: bool,
        out: &mut Vec<u8>,
    ) {
        self.encode_ascii_prefix(b'C', out);
        self.encode_ascii_char(port, out);
        self.encode_ascii_bit(c1_state, out);
        self.encode_ascii_bit(c2_state, out);
        self.encode_ascii_space(out);
    }

    fn encode_ascii_prefix(&mut self, prefix: u8, out: &mut Vec<u8>) {
        if self.line_length >= 72 {
            self.encode_ascii_newline(out);
        }
        self.encode_ascii_char(prefix, out);
    }

    fn encode_ascii_bit(&mut self, bit: bool, out: &mut Vec<u8>) {
        self.encode_ascii_char(if bit { b'1' } else { b'0' }, out);
    }

    fn encode_ascii_byte(&mut self, b: u8, out: &mut Vec<u8>) {
        self.encode_ascii_char(hex_nibble(b >> 4), out);
        self.encode_ascii_char(hex_nibble(b & 0xF), out);
    }

    fn encode_ascii_space(&mut self, out: &mut Vec<u8>) {
        self.encode_ascii_char(b' ', out);
    }

    fn encode_ascii_char(&mut self, c: u8, out: &mut Vec<u8>) {
        out.push(c);
        self.line_length += 1;
    }

    fn encode_ascii_newline(&mut self, out: &mut Vec<u8>) {
        out.push(b'\r');
        out.push(b'\n');
        self.line_length = 0;
    }
}

/// Encodes [`ViaProtocolMessage`] values into binary format for transmission.
pub struct ViaBinaryProtocolEncoder;

impl Default for ViaBinaryProtocolEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl ProtocolMessageEncoder<ViaProtocolMessage> for ViaBinaryProtocolEncoder {
    /// Encodes `message` and appends the resulting bytes to `out`.
    ///
    /// In ASCII mode a space separator is prepended before every message after the first.
    fn encode(&mut self, message: &ViaProtocolMessage, out: &mut Vec<u8>) {
        self.encode_binary(message, out);
    }
}

impl ViaBinaryProtocolEncoder {
    /// Creates a new encoder in ASCII mode.
    pub fn new() -> Self {
        Self {}
    }

    fn encode_binary(&self, message: &ViaProtocolMessage, out: &mut Vec<u8>) {
        match message {
            ViaProtocolMessage::PortState { port, port_state } => {
                out.push(Self::encode_message_byte(
                    VIA_TYPE_PORT_STATE,
                    *port,
                    false,
                    false,
                ));
                out.push(*port_state);
            }
            ViaProtocolMessage::CtrlState {
                port,
                c1_state,
                c2_state,
            } => {
                out.push(Self::encode_message_byte(
                    VIA_TYPE_CTRL_STATE,
                    *port,
                    *c1_state,
                    *c2_state,
                ));
            }
            ViaProtocolMessage::ResetPort {
                port,
                port_mask,
                reset_c1,
                reset_c2,
            } => {
                out.push(Self::encode_message_byte(
                    VIA_TYPE_RESET_PORT,
                    *port,
                    *reset_c1,
                    *reset_c2,
                ));
                out.push(*port_mask);
            }
            ViaProtocolMessage::SetPort {
                port,
                port_mask,
                set_c1,
                set_c2,
            } => {
                out.push(Self::encode_message_byte(
                    VIA_TYPE_SET_PORT,
                    *port,
                    *set_c1,
                    *set_c2,
                ));
                out.push(*port_mask);
            }
            ViaProtocolMessage::ResetCtrl {
                port,
                reset_c1,
                reset_c2,
            } => {
                out.push(Self::encode_message_byte(
                    VIA_TYPE_RESET_CTRL,
                    *port,
                    *reset_c1,
                    *reset_c2,
                ));
            }
            ViaProtocolMessage::SetCtrl {
                port,
                set_c1,
                set_c2,
            } => {
                out.push(Self::encode_message_byte(
                    VIA_TYPE_SET_CTRL,
                    *port,
                    *set_c1,
                    *set_c2,
                ));
            }
            ViaProtocolMessage::Hello => out.push(VIA_HELLO),
            ViaProtocolMessage::Goodbye => out.push(VIA_GOODBYE),
            ViaProtocolMessage::ShiftOut { data } => out.extend_from_slice(&[VIA_SHIFT_OUT, *data]),
            ViaProtocolMessage::ShiftIn => out.push(VIA_SHIFT_IN),
            ViaProtocolMessage::ShiftOutFree { data } => {
                out.extend_from_slice(&[VIA_SHIFT_OUT_FREE, *data])
            }
            ViaProtocolMessage::ShiftReply { data: Some(data) } => {
                out.extend_from_slice(&[VIA_SHIFT_REPLY_DRIVEN, *data])
            }
            ViaProtocolMessage::ShiftReply { data: None } => out.push(VIA_SHIFT_REPLY_NOT_DRIVEN),
        }
    }

    fn encode_message_byte(message_type: u8, port: u8, c1_bit: bool, c2_bit: bool) -> u8 {
        (message_type & VIA_TYPE_MASK)
            | (if port == b'B' { VIA_PORT_MASK } else { 0 })
            | (if c1_bit { VIA_CTRL1_MASK } else { 0 })
            | (if c2_bit { VIA_CTRL2_MASK } else { 0 })
    }
}

#[derive(Debug)]
enum AsciiDecoderState {
    /// Waiting for the start of a message.
    Idle,
    PortState {
        port: u8,
    },
    PortStateHigh {
        port: u8,
        high_nibble: u8,
    },
    CtrlState,
    CtrlStatePort {
        port: u8,
    },
    CtrlStatePin1 {
        port: u8,
        pin: bool,
    },
    Reset,
    ResetPort {
        port: u8,
    },
    ResetPortHigh {
        port: u8,
        high_nibble: u8,
    },
    Set,
    SetPort {
        port: u8,
    },
    SetPortHigh {
        port: u8,
        high_nibble: u8,
    },
    ResetCtrl,
    ResetCtrlPort {
        port: u8,
    },
    SetCtrl,
    SetCtrlPort {
        port: u8,
    },
}

/// Decodes an ASCII-encoded byte stream into [`ViaProtocolMessage`] values.
///
/// Invalid data is silently ignored per the protocol specification.
pub struct ViaAsciiProtocolDecoder {
    /// Internal parse state.
    state: AsciiDecoderState,
}

impl Default for ViaAsciiProtocolDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl ProtocolMessageDecoder<ViaProtocolMessage> for ViaAsciiProtocolDecoder {
    /// Feeds a single byte into the decoder.
    ///
    /// Returns `Some(message)` when a complete, valid message has been decoded, or `None`
    /// if more bytes are needed or the byte was ignored.
    fn feed(&mut self, byte: u8) -> Option<ViaProtocolMessage> {
        self.feed_ascii(byte)
    }
}

impl ViaAsciiProtocolDecoder {
    /// Creates a new decoder with no format selected.
    pub fn new() -> Self {
        Self {
            state: AsciiDecoderState::Idle,
        }
    }

    fn feed_ascii(&mut self, byte: u8) -> Option<ViaProtocolMessage> {
        match &self.state {
            AsciiDecoderState::Idle => {
                match byte.to_ascii_uppercase() {
                    b'A' => {
                        self.state = AsciiDecoderState::PortState { port: b'A' };
                    }
                    b'B' => {
                        self.state = AsciiDecoderState::PortState { port: b'B' };
                    }
                    b'C' => {
                        self.state = AsciiDecoderState::CtrlState;
                    }
                    b'R' => {
                        self.state = AsciiDecoderState::Reset;
                    }
                    b'S' => {
                        self.state = AsciiDecoderState::Set;
                    }
                    _ => {}
                }
                None
            }
            AsciiDecoderState::PortState { port } => {
                if let Some(high_nibble) = parse_hex_nibble(byte) {
                    self.state = AsciiDecoderState::PortStateHigh {
                        port: *port,
                        high_nibble,
                    };
                } else {
                    self.state = AsciiDecoderState::Idle;
                }
                None
            }
            AsciiDecoderState::PortStateHigh { port, high_nibble } => {
                let port = *port;
                let high_nibble = *high_nibble;
                self.state = AsciiDecoderState::Idle;
                if let Some(low_nibble) = parse_hex_nibble(byte) {
                    let port_state = high_nibble << 4 | low_nibble;
                    Some(ViaProtocolMessage::PortState { port, port_state })
                } else {
                    None
                }
            }
            AsciiDecoderState::CtrlState => {
                let port = byte.to_ascii_uppercase();
                match port {
                    b'A' | b'B' => {
                        self.state = AsciiDecoderState::CtrlStatePort { port };
                    }
                    _ => {
                        self.state = AsciiDecoderState::Idle;
                    }
                }
                None
            }
            AsciiDecoderState::CtrlStatePort { port } => {
                match byte {
                    b'0' | b'1' => {
                        self.state = AsciiDecoderState::CtrlStatePin1 {
                            port: *port,
                            pin: byte == b'1',
                        };
                    }
                    _ => {
                        self.state = AsciiDecoderState::Idle;
                    }
                }
                None
            }
            AsciiDecoderState::CtrlStatePin1 { port, pin } => match byte {
                b'0' | b'1' => Some(ViaProtocolMessage::CtrlState {
                    port: *port,
                    c1_state: *pin,
                    c2_state: byte == b'1',
                }),
                _ => {
                    self.state = AsciiDecoderState::Idle;
                    None
                }
            },
            AsciiDecoderState::Reset => {
                let port = byte.to_ascii_uppercase();
                match port {
                    b'A' | b'B' => {
                        self.state = AsciiDecoderState::ResetPort { port };
                    }
                    b'C' => {
                        self.state = AsciiDecoderState::ResetCtrl;
                    }
                    _ => {
                        self.state = AsciiDecoderState::Idle;
                    }
                }
                None
            }
            AsciiDecoderState::ResetPort { port } => {
                if let Some(high_nibble) = parse_hex_nibble(byte) {
                    self.state = AsciiDecoderState::ResetPortHigh {
                        port: *port,
                        high_nibble,
                    };
                } else {
                    self.state = AsciiDecoderState::Idle;
                }
                None
            }
            AsciiDecoderState::ResetPortHigh { port, high_nibble } => {
                let port = *port;
                let high_nibble = *high_nibble;
                self.state = AsciiDecoderState::Idle;
                if let Some(low_nibble) = parse_hex_nibble(byte) {
                    let port_mask = high_nibble << 4 | low_nibble;
                    Some(ViaProtocolMessage::ResetPort {
                        port,
                        port_mask,
                        reset_c1: false,
                        reset_c2: false,
                    })
                } else {
                    None
                }
            }
            AsciiDecoderState::Set => {
                let port = byte.to_ascii_uppercase();
                match port {
                    b'A' | b'B' => {
                        self.state = AsciiDecoderState::SetPort { port };
                    }
                    b'C' => {
                        self.state = AsciiDecoderState::SetCtrl;
                    }
                    _ => {
                        self.state = AsciiDecoderState::Idle;
                    }
                }
                None
            }
            AsciiDecoderState::SetPort { port } => {
                if let Some(high_nibble) = parse_hex_nibble(byte) {
                    self.state = AsciiDecoderState::SetPortHigh {
                        port: *port,
                        high_nibble,
                    };
                } else {
                    self.state = AsciiDecoderState::Idle;
                }
                None
            }
            AsciiDecoderState::SetPortHigh { port, high_nibble } => {
                let port = *port;
                let high_nibble = *high_nibble;
                self.state = AsciiDecoderState::Idle;
                if let Some(low_nibble) = parse_hex_nibble(byte) {
                    let port_mask = high_nibble << 4 | low_nibble;
                    Some(ViaProtocolMessage::SetPort {
                        port,
                        port_mask,
                        set_c1: false,
                        set_c2: false,
                    })
                } else {
                    None
                }
            }
            AsciiDecoderState::ResetCtrl => {
                let port = byte.to_ascii_uppercase();
                match port {
                    b'A' | b'B' => {
                        self.state = AsciiDecoderState::ResetCtrlPort { port };
                    }
                    _ => {
                        self.state = AsciiDecoderState::Idle;
                    }
                }
                None
            }
            AsciiDecoderState::ResetCtrlPort { port } => {
                let port = *port;
                self.state = AsciiDecoderState::Idle;
                match byte {
                    b'1' | b'2' => Some(ViaProtocolMessage::ResetCtrl {
                        port,
                        reset_c1: byte == b'1',
                        reset_c2: byte == b'2',
                    }),
                    _ => None,
                }
            }
            AsciiDecoderState::SetCtrl => {
                let port = byte.to_ascii_uppercase();
                match port {
                    b'A' | b'B' => {
                        self.state = AsciiDecoderState::SetCtrlPort { port };
                    }
                    _ => {
                        self.state = AsciiDecoderState::Idle;
                    }
                }
                None
            }
            AsciiDecoderState::SetCtrlPort { port } => {
                let port = *port;
                self.state = AsciiDecoderState::Idle;
                match byte {
                    b'1' | b'2' => Some(ViaProtocolMessage::SetCtrl {
                        port,
                        set_c1: byte == b'1',
                        set_c2: byte == b'2',
                    }),
                    _ => None,
                }
            }
        }
    }
}

#[derive(Debug)]
enum BinaryDecoderState {
    Idle,
    PortState { message: u8 },
    ResetPort { message: u8 },
    SetPort { message: u8 },
    ShiftReply,
}

/// Decodes a binary-encoded byte stream into [`ViaProtocolMessage`] values.
///
/// Invalid data is silently ignored per the protocol specification. A decoder made by
/// [`new_exclusive`](Self::new_exclusive) also decodes the exclusive protocol's peer messages
/// (Hello, Goodbye, and the Shift Replies); one made by [`new`](Self::new) ignores them.
pub struct ViaBinaryProtocolDecoder {
    state: BinaryDecoderState,
    exclusive: bool,
}

impl Default for ViaBinaryProtocolDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl ProtocolMessageDecoder<ViaProtocolMessage> for ViaBinaryProtocolDecoder {
    /// Feeds a single byte into the decoder.
    ///
    /// Returns `Some(message)` when a complete, valid message has been decoded, or `None`
    /// if more bytes are needed or the byte was ignored.
    fn feed(&mut self, byte: u8) -> Option<ViaProtocolMessage> {
        self.feed_binary(byte)
    }
}

impl ViaBinaryProtocolDecoder {
    /// Creates a new decoder for the binary protocol.
    pub fn new() -> Self {
        Self {
            state: BinaryDecoderState::Idle,
            exclusive: false,
        }
    }

    /// Creates a new decoder for the exclusive protocol.
    pub fn new_exclusive() -> Self {
        Self {
            state: BinaryDecoderState::Idle,
            exclusive: true,
        }
    }

    fn feed_binary(&mut self, byte: u8) -> Option<ViaProtocolMessage> {
        match self.state {
            BinaryDecoderState::Idle => match byte & VIA_TYPE_MASK {
                VIA_TYPE_PORT_STATE => {
                    self.state = BinaryDecoderState::PortState { message: byte };
                    None
                }
                VIA_TYPE_CTRL_STATE => Some(ViaProtocolMessage::CtrlState {
                    port: if byte & VIA_PORT_MASK == 0 {
                        b'A'
                    } else {
                        b'B'
                    },
                    c1_state: byte & VIA_CTRL1_MASK != 0,
                    c2_state: byte & VIA_CTRL2_MASK != 0,
                }),
                VIA_TYPE_RESET_PORT => {
                    self.state = BinaryDecoderState::ResetPort { message: byte };
                    None
                }
                VIA_TYPE_SET_PORT => {
                    self.state = BinaryDecoderState::SetPort { message: byte };
                    None
                }
                VIA_TYPE_RESET_CTRL => Some(ViaProtocolMessage::ResetCtrl {
                    port: if byte & VIA_PORT_MASK == 0 {
                        b'A'
                    } else {
                        b'B'
                    },
                    reset_c1: byte & VIA_CTRL1_MASK != 0,
                    reset_c2: byte & VIA_CTRL2_MASK != 0,
                }),
                VIA_TYPE_SET_CTRL => Some(ViaProtocolMessage::SetCtrl {
                    port: if byte & VIA_PORT_MASK == 0 {
                        b'A'
                    } else {
                        b'B'
                    },
                    set_c1: byte & VIA_CTRL1_MASK != 0,
                    set_c2: byte & VIA_CTRL2_MASK != 0,
                }),
                _ if !self.exclusive => None,
                _ => match byte {
                    VIA_HELLO => Some(ViaProtocolMessage::Hello),
                    VIA_GOODBYE => Some(ViaProtocolMessage::Goodbye),
                    VIA_SHIFT_REPLY_DRIVEN => {
                        self.state = BinaryDecoderState::ShiftReply;
                        None
                    }
                    VIA_SHIFT_REPLY_NOT_DRIVEN => {
                        Some(ViaProtocolMessage::ShiftReply { data: None })
                    }
                    _ => None,
                },
            },
            BinaryDecoderState::ShiftReply => {
                self.state = BinaryDecoderState::Idle;
                Some(ViaProtocolMessage::ShiftReply { data: Some(byte) })
            }
            BinaryDecoderState::PortState { message } => {
                self.state = BinaryDecoderState::Idle;
                Some(ViaProtocolMessage::PortState {
                    port: if message & VIA_PORT_MASK == 0 {
                        b'A'
                    } else {
                        b'B'
                    },
                    port_state: byte,
                })
            }
            BinaryDecoderState::ResetPort { message } => {
                self.state = BinaryDecoderState::Idle;
                Some(ViaProtocolMessage::ResetPort {
                    port: if message & VIA_PORT_MASK == 0 {
                        b'A'
                    } else {
                        b'B'
                    },
                    port_mask: byte,
                    reset_c1: message & VIA_CTRL1_MASK != 0,
                    reset_c2: message & VIA_CTRL2_MASK != 0,
                })
            }
            BinaryDecoderState::SetPort { message } => {
                self.state = BinaryDecoderState::Idle;
                Some(ViaProtocolMessage::SetPort {
                    port: if message & VIA_PORT_MASK == 0 {
                        b'A'
                    } else {
                        b'B'
                    },
                    port_mask: byte,
                    set_c1: message & VIA_CTRL1_MASK != 0,
                    set_c2: message & VIA_CTRL2_MASK != 0,
                })
            }
        }
    }
}

fn hex_nibble(n: u8) -> u8 {
    if n < 10 { b'0' + n } else { b'A' + n - 10 }
}

fn parse_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ascii_encoder_and_out() -> (ViaAsciiProtocolEncoder, Vec<u8>) {
        (ViaAsciiProtocolEncoder::new(), Vec::new())
    }

    #[test]
    fn encode_ascii_port_a_state() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::PortState {
                port: b'A',
                port_state: 0x55,
            },
            &mut out,
        );
        assert_eq!(out, b"A55 ");
    }

    #[test]
    fn encode_ascii_port_b_state() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::PortState {
                port: b'B',
                port_state: 0xAA,
            },
            &mut out,
        );
        assert_eq!(out, b"BAA ");
    }

    #[test]
    fn encode_ascii_port_a_ctrl_state() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: true,
                c2_state: true,
            },
            &mut out,
        );
        assert_eq!(out, b"CA11 ");
    }

    #[test]
    fn encode_ascii_port_b_ctrl_state() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state: true,
                c2_state: true,
            },
            &mut out,
        );
        assert_eq!(out, b"CB11 ");
    }

    #[test]
    fn encode_ascii_port_a_reset_without_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetPort {
                port: b'A',
                port_mask: 0x55,
                reset_c1: false,
                reset_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, b"RA55 ");
    }

    #[test]
    fn encode_ascii_port_a_reset_with_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetPort {
                port: b'A',
                port_mask: 0x55,
                reset_c1: true,
                reset_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"RA55 RCA1 RCA2 ");
    }

    #[test]
    fn encode_ascii_port_b_reset_without_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetPort {
                port: b'B',
                port_mask: 0xAA,
                reset_c1: false,
                reset_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, b"RBAA ");
    }

    #[test]
    fn encode_ascii_port_b_reset_with_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetPort {
                port: b'B',
                port_mask: 0xAA,
                reset_c1: true,
                reset_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"RBAA RCB1 RCB2 ");
    }

    #[test]
    fn encode_ascii_port_a_set_without_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetPort {
                port: b'A',
                port_mask: 0x55,
                set_c1: false,
                set_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, b"SA55 ");
    }

    #[test]
    fn encode_ascii_port_a_set_with_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetPort {
                port: b'A',
                port_mask: 0x55,
                set_c1: true,
                set_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"SA55 SCA1 SCA2 ");
    }

    #[test]
    fn encode_ascii_port_b_set_without_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetPort {
                port: b'B',
                port_mask: 0xAA,
                set_c1: false,
                set_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, b"SBAA ");
    }

    #[test]
    fn encode_ascii_port_b_set_with_ctrl_mask() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetPort {
                port: b'B',
                port_mask: 0xAA,
                set_c1: true,
                set_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"SBAA SCB1 SCB2 ");
    }

    #[test]
    fn encode_ascii_port_a_reset_ctrl() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetCtrl {
                port: b'A',
                reset_c1: true,
                reset_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"RCA1 RCA2 ");
    }

    #[test]
    fn encode_ascii_port_b_reset_ctrl() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetCtrl {
                port: b'B',
                reset_c1: true,
                reset_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"RCB1 RCB2 ");
    }

    #[test]
    fn encode_ascii_port_a_set_ctrl() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetCtrl {
                port: b'A',
                set_c1: true,
                set_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"SCA1 SCA2 ");
    }

    #[test]
    fn encode_ascii_port_b_set_ctrl() {
        let (mut enc, mut out) = ascii_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetCtrl {
                port: b'B',
                set_c1: true,
                set_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, b"SCB1 SCB2 ");
    }

    #[test]
    fn encode_ascii_inserts_newline() {
        let mut encoder = ViaAsciiProtocolEncoder::new();
        let mut out: Vec<u8> = Vec::new();
        let mut expected: String = String::new();
        for _ in 0..(72 / 4) {
            encoder.encode(
                &ViaProtocolMessage::PortState {
                    port: b'A',
                    port_state: 0xFF,
                },
                &mut out,
            );
            expected.push_str("AFF ");
        }
        assert_eq!(out, expected.as_bytes());
        encoder.encode(
            &ViaProtocolMessage::PortState {
                port: b'A',
                port_state: 0xFF,
            },
            &mut out,
        );
        expected.push_str("\r\nAFF ");
        assert_eq!(out, expected.as_bytes());
    }

    fn binary_encoder_and_out() -> (ViaBinaryProtocolEncoder, Vec<u8>) {
        (ViaBinaryProtocolEncoder::new(), Vec::new())
    }

    #[test]
    fn encode_binary_port_a_state() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::PortState {
                port: b'A',
                port_state: 0x55,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10000000, 0b01010101]);
    }

    #[test]
    fn encode_binary_port_b_state() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::PortState {
                port: b'B',
                port_state: 0xAA,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10000100, 0b10101010]);
    }

    #[test]
    fn encode_binary_port_a_ctrl_state() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: false,
                c2_state: true,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10010001]);
    }

    #[test]
    fn encode_binary_port_b_ctrl_state() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state: true,
                c2_state: false,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10010110]);
    }

    #[test]
    fn encode_binary_port_a_reset() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetPort {
                port: b'A',
                port_mask: 0x55,
                reset_c1: false,
                reset_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10100001, 0b01010101]);
    }

    #[test]
    fn encode_binary_port_b_reset() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetPort {
                port: b'B',
                port_mask: 0xAA,
                reset_c1: true,
                reset_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10100110, 0b10101010]);
    }

    #[test]
    fn encode_binary_port_a_set() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetPort {
                port: b'A',
                port_mask: 0x55,
                set_c1: false,
                set_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10110001, 0b01010101]);
    }

    #[test]
    fn encode_binary_port_b_set() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetPort {
                port: b'B',
                port_mask: 0xAA,
                set_c1: true,
                set_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, &[0b10110110, 0b10101010]);
    }

    #[test]
    fn encode_binary_port_a_ctrl_reset() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetCtrl {
                port: b'A',
                reset_c1: false,
                reset_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, &[0b11000001]);
    }

    #[test]
    fn encode_binary_port_b_ctrl_reset() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::ResetCtrl {
                port: b'B',
                reset_c1: true,
                reset_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, &[0b11000110]);
    }

    #[test]
    fn encode_binary_port_a_ctrl_set() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetCtrl {
                port: b'A',
                set_c1: false,
                set_c2: true,
            },
            &mut out,
        );
        assert_eq!(out, &[0b11010001]);
    }

    #[test]
    fn encode_binary_port_b_ctrl_set() {
        let (mut enc, mut out) = binary_encoder_and_out();
        enc.encode(
            &ViaProtocolMessage::SetCtrl {
                port: b'B',
                set_c1: true,
                set_c2: false,
            },
            &mut out,
        );
        assert_eq!(out, &[0b11010110]);
    }

    #[test]
    fn decode_ascii_port_a_state() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'A').is_none());
        assert!(decoder.feed(b'5').is_none());
        let message = decoder.feed(b'A');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::PortState {
                port: b'A',
                port_state: 0x5A
            })
        );
    }

    #[test]
    fn decode_ascii_port_b_state() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'B').is_none());
        assert!(decoder.feed(b'A').is_none());
        let message = decoder.feed(b'5');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::PortState {
                port: b'B',
                port_state: 0xA5
            })
        );
    }

    #[test]
    fn decode_ascii_port_a_ctrl_state() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'C').is_none());
        assert!(decoder.feed(b'A').is_none());
        assert!(decoder.feed(b'0').is_none());
        let message = decoder.feed(b'1');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: false,
                c2_state: true
            })
        );
    }

    #[test]
    fn decode_ascii_port_b_ctrl_state() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'C').is_none());
        assert!(decoder.feed(b'B').is_none());
        assert!(decoder.feed(b'1').is_none());
        let message = decoder.feed(b'0');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state: true,
                c2_state: false
            })
        );
    }

    #[test]
    fn decode_ascii_port_a_reset() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'R').is_none());
        assert!(decoder.feed(b'A').is_none());
        assert!(decoder.feed(b'5').is_none());
        let message = decoder.feed(b'A');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetPort {
                port: b'A',
                port_mask: 0x5A,
                reset_c1: false,
                reset_c2: false
            })
        );
    }

    #[test]
    fn decode_ascii_port_b_reset() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'R').is_none());
        assert!(decoder.feed(b'B').is_none());
        assert!(decoder.feed(b'A').is_none());
        let message = decoder.feed(b'5');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetPort {
                port: b'B',
                port_mask: 0xA5,
                reset_c1: false,
                reset_c2: false
            })
        );
    }

    #[test]
    fn decode_ascii_port_a_set() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'S').is_none());
        assert!(decoder.feed(b'A').is_none());
        assert!(decoder.feed(b'5').is_none());
        let message = decoder.feed(b'A');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetPort {
                port: b'A',
                port_mask: 0x5A,
                set_c1: false,
                set_c2: false
            })
        );
    }

    #[test]
    fn decode_ascii_port_b_set() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'S').is_none());
        assert!(decoder.feed(b'B').is_none());
        assert!(decoder.feed(b'A').is_none());
        let message = decoder.feed(b'5');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetPort {
                port: b'B',
                port_mask: 0xA5,
                set_c1: false,
                set_c2: false
            })
        );
    }

    #[test]
    fn decode_ascii_port_a_ctrl_reset() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'R').is_none());
        assert!(decoder.feed(b'C').is_none());
        assert!(decoder.feed(b'A').is_none());
        let message = decoder.feed(b'1');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetCtrl {
                port: b'A',
                reset_c1: true,
                reset_c2: false
            })
        );
    }

    #[test]
    fn decode_ascii_port_b_ctrl_reset() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'R').is_none());
        assert!(decoder.feed(b'C').is_none());
        assert!(decoder.feed(b'B').is_none());
        let message = decoder.feed(b'2');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetCtrl {
                port: b'B',
                reset_c1: false,
                reset_c2: true
            })
        );
    }

    #[test]
    fn decode_ascii_port_a_ctrl_set() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'S').is_none());
        assert!(decoder.feed(b'C').is_none());
        assert!(decoder.feed(b'A').is_none());
        let message = decoder.feed(b'1');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetCtrl {
                port: b'A',
                set_c1: true,
                set_c2: false
            })
        );
    }

    #[test]
    fn decode_ascii_port_b_ctrl_set() {
        let mut decoder = ViaAsciiProtocolDecoder::new();
        assert!(decoder.feed(b'S').is_none());
        assert!(decoder.feed(b'C').is_none());
        assert!(decoder.feed(b'B').is_none());
        let message = decoder.feed(b'2');
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetCtrl {
                port: b'B',
                set_c1: false,
                set_c2: true
            })
        );
    }

    #[test]
    fn decode_binary_port_a_state() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        assert!(decoder.feed(VIA_TYPE_PORT_STATE).is_none());
        let message = decoder.feed(0x55);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::PortState {
                port: b'A',
                port_state: 0x55
            })
        );
    }

    #[test]
    fn decode_binary_port_b_state() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        assert!(decoder.feed(VIA_TYPE_PORT_STATE | VIA_PORT_MASK).is_none());
        let message = decoder.feed(0x55);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::PortState {
                port: b'B',
                port_state: 0x55
            })
        );
    }

    #[test]
    fn decode_binary_port_a_ctrl_state() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        let message = decoder.feed(VIA_TYPE_CTRL_STATE | VIA_CTRL1_MASK | VIA_CTRL2_MASK);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: true,
                c2_state: true
            })
        );
    }

    #[test]
    fn decode_binary_port_b_ctrl_state() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        let message = decoder.feed(VIA_TYPE_CTRL_STATE | VIA_PORT_MASK | VIA_CTRL2_MASK);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state: false,
                c2_state: true
            })
        );
    }

    #[test]
    fn decode_binary_port_a_reset() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        assert!(
            decoder
                .feed(VIA_TYPE_RESET_PORT | VIA_CTRL1_MASK | VIA_CTRL2_MASK)
                .is_none()
        );
        let message = decoder.feed(0x55);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetPort {
                port: b'A',
                port_mask: 0x55,
                reset_c1: true,
                reset_c2: true
            })
        );
    }

    #[test]
    fn decode_binary_port_b_reset() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        assert!(
            decoder
                .feed(VIA_TYPE_RESET_PORT | VIA_PORT_MASK | VIA_CTRL1_MASK)
                .is_none()
        );
        let message = decoder.feed(0x55);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetPort {
                port: b'B',
                port_mask: 0x55,
                reset_c1: true,
                reset_c2: false
            })
        );
    }

    #[test]
    fn decode_binary_port_a_set() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        assert!(
            decoder
                .feed(VIA_TYPE_SET_PORT | VIA_CTRL1_MASK | VIA_CTRL2_MASK)
                .is_none()
        );
        let message = decoder.feed(0xAA);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetPort {
                port: b'A',
                port_mask: 0xAA,
                set_c1: true,
                set_c2: true
            })
        );
    }

    #[test]
    fn decode_binary_port_b_set() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        assert!(
            decoder
                .feed(VIA_TYPE_SET_PORT | VIA_PORT_MASK | VIA_CTRL2_MASK)
                .is_none()
        );
        let message = decoder.feed(0xAA);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetPort {
                port: b'B',
                port_mask: 0xAA,
                set_c1: false,
                set_c2: true
            })
        );
    }

    #[test]
    fn decode_binary_port_a_ctrl_reset() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        let message = decoder.feed(VIA_TYPE_RESET_CTRL | VIA_CTRL1_MASK | VIA_CTRL2_MASK);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetCtrl {
                port: b'A',
                reset_c1: true,
                reset_c2: true
            })
        );
    }

    #[test]
    fn decode_binary_port_b_ctrl_reset() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        let message = decoder.feed(VIA_TYPE_RESET_CTRL | VIA_PORT_MASK | VIA_CTRL2_MASK);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::ResetCtrl {
                port: b'B',
                reset_c1: false,
                reset_c2: true
            })
        );
    }

    #[test]
    fn decode_binary_port_a_ctrl_set() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        let message = decoder.feed(VIA_TYPE_SET_CTRL | VIA_CTRL1_MASK | VIA_CTRL2_MASK);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetCtrl {
                port: b'A',
                set_c1: true,
                set_c2: true
            })
        );
    }

    #[test]
    fn decode_binary_port_b_ctrl_set() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        let message = decoder.feed(VIA_TYPE_SET_CTRL | VIA_PORT_MASK | VIA_CTRL2_MASK);
        assert_eq!(
            message,
            Some(ViaProtocolMessage::SetCtrl {
                port: b'B',
                set_c1: false,
                set_c2: true
            })
        );
    }

    /// Encodes `message` with the exclusive encoder and decodes it with the exclusive decoder.
    fn exclusive_round_trip(message: ViaProtocolMessage) -> (Vec<u8>, Vec<ViaProtocolMessage>) {
        let mut encoder = new_exclusive_encoder();
        let mut decoder = new_exclusive_decoder();
        let mut out = Vec::new();
        encoder.encode(&message, &mut out);
        let decoded = out.iter().filter_map(|&b| decoder.feed(b)).collect();
        (out, decoded)
    }

    #[test]
    fn exclusive_encodes_every_new_message() {
        let cases = [
            (ViaProtocolMessage::Hello, vec![0b1111_0001]),
            (ViaProtocolMessage::Goodbye, vec![0b1111_0000]),
            (
                ViaProtocolMessage::ShiftOut { data: 0xA5 },
                vec![0b1110_0000, 0xA5],
            ),
            (ViaProtocolMessage::ShiftIn, vec![0b1110_0001]),
            (
                ViaProtocolMessage::ShiftOutFree { data: 0x3C },
                vec![0b1110_0010, 0x3C],
            ),
            (
                ViaProtocolMessage::ShiftReply { data: Some(0x81) },
                vec![0b1110_1000, 0x81],
            ),
            (
                ViaProtocolMessage::ShiftReply { data: None },
                vec![0b1110_1001],
            ),
        ];
        for (message, bytes) in cases {
            let mut encoder = new_exclusive_encoder();
            let mut out = Vec::new();
            encoder.encode(&message, &mut out);
            assert_eq!(out, bytes, "{message:?}");
        }
    }

    #[test]
    fn exclusive_round_trips_peer_messages() {
        for message in [
            ViaProtocolMessage::Hello,
            ViaProtocolMessage::Goodbye,
            ViaProtocolMessage::ShiftReply { data: Some(0x00) },
            ViaProtocolMessage::ShiftReply { data: Some(0xFF) },
            ViaProtocolMessage::ShiftReply { data: Some(0xE8) },
            ViaProtocolMessage::ShiftReply { data: None },
        ] {
            let (_, decoded) = exclusive_round_trip(message);
            assert_eq!(decoded, vec![message]);
        }
    }

    #[test]
    fn exclusive_round_trips_binary_messages() {
        for message in [
            ViaProtocolMessage::PortState {
                port: b'B',
                port_state: 0xF1,
            },
            ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: true,
                c2_state: false,
            },
            ViaProtocolMessage::SetPort {
                port: b'A',
                port_mask: 0xE0,
                set_c1: false,
                set_c2: true,
            },
            ViaProtocolMessage::ResetCtrl {
                port: b'B',
                reset_c1: true,
                reset_c2: true,
            },
        ] {
            let (_, decoded) = exclusive_round_trip(message);
            assert_eq!(decoded, vec![message]);
        }
    }

    #[test]
    fn exclusive_decodes_driven_reply_split_across_feeds() {
        let mut decoder = new_exclusive_decoder();
        assert_eq!(decoder.feed(0b1110_1000), None);
        // The data byte looks like a Hello type byte; it must be taken as data.
        assert_eq!(
            decoder.feed(0b1111_0001),
            Some(ViaProtocolMessage::ShiftReply { data: Some(0xF1) })
        );
        assert_eq!(decoder.feed(0b1111_0001), Some(ViaProtocolMessage::Hello));
    }

    #[test]
    fn exclusive_decodes_a_stream_of_messages() {
        let mut decoder = new_exclusive_decoder();
        let bytes = [
            0b1111_0001,
            VIA_TYPE_PORT_STATE,
            0x12,
            0b1110_1001,
            0b1110_1000,
            0x34,
            0b1111_0000,
        ];
        let decoded: Vec<_> = bytes.iter().filter_map(|&b| decoder.feed(b)).collect();
        assert_eq!(
            decoded,
            vec![
                ViaProtocolMessage::Hello,
                ViaProtocolMessage::PortState {
                    port: b'A',
                    port_state: 0x12
                },
                ViaProtocolMessage::ShiftReply { data: None },
                ViaProtocolMessage::ShiftReply { data: Some(0x34) },
                ViaProtocolMessage::Goodbye,
            ]
        );
    }

    #[test]
    fn exclusive_decoder_ignores_via_to_peer_messages() {
        let mut decoder = new_exclusive_decoder();
        // Shift Out and Shift Out (free-running) carry a data byte, but the decoder doesn't
        // know that: their data bytes are taken as type bytes and ignored if unknown. Use data
        // bytes with the high bit clear, which every decoder ignores in the idle state.
        for b in [0b1110_0000, 0x55, 0b1110_0001, 0b1110_0010, 0x2A] {
            assert_eq!(decoder.feed(b), None, "{b:#010b}");
        }
        // The decoder is idle afterwards.
        assert_eq!(decoder.feed(0b1111_0001), Some(ViaProtocolMessage::Hello));
    }

    #[test]
    fn exclusive_decoder_ignores_unknown_low_nibbles() {
        let mut decoder = new_exclusive_decoder();
        let known = [0b1110_1000, 0b1110_1001, 0b1111_0000, 0b1111_0001];
        for b in 0xE0..=0xFFu8 {
            if known.contains(&b) {
                continue;
            }
            assert_eq!(decoder.feed(b), None, "{b:#010b}");
            // Still idle: the next byte isn't taken as a data byte.
            assert_eq!(
                decoder.feed(0b1111_0001),
                Some(ViaProtocolMessage::Hello),
                "after {b:#010b}"
            );
        }
    }

    #[test]
    fn binary_decoder_ignores_exclusive_type_bytes() {
        let mut decoder = ViaBinaryProtocolDecoder::new();
        for b in 0xE0..=0xFFu8 {
            assert_eq!(decoder.feed(b), None, "{b:#010b}");
            // Still idle: a following Port State decodes normally.
            assert_eq!(decoder.feed(VIA_TYPE_PORT_STATE), None);
            assert_eq!(
                decoder.feed(0x42),
                Some(ViaProtocolMessage::PortState {
                    port: b'A',
                    port_state: 0x42
                }),
                "after {b:#010b}"
            );
        }
    }

    #[test]
    fn binary_new_decoder_ignores_exclusive_type_bytes() {
        let mut decoder = new_decoder(ProtocolMessageEncoding::Binary);
        for b in [0b1111_0001, 0b1111_0000, 0b1110_1001, 0b1110_1000, 0x77] {
            assert_eq!(decoder.feed(b), None, "{b:#010b}");
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "exclusive message")]
    fn ascii_encoder_rejects_exclusive_messages_in_debug() {
        let (mut encoder, mut out) = ascii_encoder_and_out();
        encoder.encode(&ViaProtocolMessage::ShiftIn, &mut out);
    }
}
