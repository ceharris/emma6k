//! WDC 65C22 Versatile Interface Adapter (VIA).
//!
//! Provides 16 addressable registers (offsets 0x0-0xF):
//!
//! | Offset | Name  | Description                            |
//! |--------|-------|----------------------------------------|
//! | 0x0    | ORB   | Output Register B / Input Register B  |
//! | 0x1    | ORA   | Output Register A / Input Register A  |
//! | 0x2    | DDRB  | Data Direction Register B              |
//! | 0x3    | DDRA  | Data Direction Register A              |
//! | 0x4    | T1CL  | Timer 1 Counter Low (read) / Latch Low (write) |
//! | 0x5    | T1CH  | Timer 1 Counter High                   |
//! | 0x6    | T1LL  | Timer 1 Latch Low                      |
//! | 0x7    | T1LH  | Timer 1 Latch High                     |
//! | 0x8    | T2CL  | Timer 2 Counter Low (read) / Latch Low (write) |
//! | 0x9    | T2CH  | Timer 2 Counter High                   |
//! | 0xA    | SR    | Shift Register                         |
//! | 0xB    | ACR   | Auxiliary Control Register             |
//! | 0xC    | PCR   | Peripheral Control Register            |
//! | 0xD    | IFR   | Interrupt Flag Register                |
//! | 0xE    | IER   | Interrupt Enable Register              |
//! | 0xF    | ORA_NH| Output Register A (no handshake)       |
//!
//! **ACR bit layout:**
//! - Bit 0: PA latch enable (latch IRA on CA1 active edge)
//! - Bit 1: PB latch enable (latch IRB on CB1 active edge)
//! - Bits 4–2: Shift register mode (000=off, 001=in/T2, 010=in/PHI2, 011=in/ext,
//!   100=out free/T2, 101=out/T2, 110=out/PHI2, 111=out/ext)
//! - Bit 5: T2 timer mode (0=timed, 1=count PB6)
//! - Bits 7–6: T1 mode (00/01=one-shot, 10/11=free-run)
//!
//! **PCR bit layout:**
//! - Bit 0: CA1 edge select (0=negative, 1=positive)
//! - Bits 3–1: CA2 control
//! - Bit 4: CB1 edge select
//! - Bits 7–5: CB2 control
//!
//! **IFR/IER bit layout:**
//! - Bit 0: CA2
//! - Bit 1: CA1
//! - Bit 2: Shift register complete
//! - Bit 3: CB2
//! - Bit 4: CB1
//! - Bit 5: T2 timeout
//! - Bit 6: T1 timeout
//! - Bit 7: IRQ active (IFR) / set-not-clear (IER write)
//!
//! # Virtual peripheral connections
//!
//! Virtual peripherals connect to the VIA over byte-stream transports using the
//! [`via`] message protocol. Any of the available transports may be
//! attached to the device; socket-based transports have the advantage of allowing multiple
//! peripherals to attach to the device. As is the case with real hardware, when multiple
//! peripherals share the GPIO pins of the VIA, care must be taken to avoid conflict.
//!
//! All messages sent by the VIA are conveyed to all connected peripherals by the underlying
//! transport implementation. Any change in the VIA's state by a peripheral will be conveyed to
//! all peripherals. When a peripheral connects, a state dump is triggered such that the newly
//! connected peripheral will be aware of the current state.
//!
//! Inbound messages from peripherals are serviced at each `tick` on the bus, and before the
//! VIA's timers are updated.
//!
//! ## Exclusive peer
//!
//! With the [`exclusive`](ViaProtocol::Exclusive) protocol, the VIA has a single peer on a
//! `pipe:` transport, attached with
//! [`attach_exclusive_transport`](Via6522::attach_exclusive_transport). It sends the peer nothing
//! until the peer sends Hello, which starts a session and brings a state dump; Goodbye, or the
//! pipe closing, ends the session. The VIA doesn't echo back state the peer itself set, but still
//! reports changes it makes in response, such as a CB2 handshake released by a CB1 edge.
//!
//! In the internal-clock shift register modes, a shift is one message, not sixteen CB1/CB2 edges:
//! Shift Out (`101`, `110`) or Shift In (`001`, `010`), each answered by one Shift Reply, or a
//! Shift Out (free-running) per rotation in mode `100`, which takes no reply. A shift completes,
//! setting IFR2, once its hardware duration (16 cycles under PHI2, `16 * (N + 2)` under T2) has
//! passed and its reply has arrived. An SR access that finds a shift's reply still due waits for
//! it, with emulated time stopped, for up to 100 ms; on timeout the shift completes as "not
//! driven", the error is reported as a device event, and the late reply is discarded. A shift-in
//! that isn't driven reads the level CB2 holds in every bit. The external-clock modes still
//! exchange CB1/CB2 edges.
//!

use super::protocol::manager::ProtocolManager;
use super::protocol::via::{ViaProtocol, ViaProtocolMessage};
use super::protocol::{
    ProtocolMessageDecoder, ProtocolMessageEncoder, ProtocolMessageEncoding, via,
};
use super::{DeviceEvent, ErrorSender, IoDevice};
use crate::{
    ChannelRelay, LogCategory, LogLevel, LogSender, Transport, TransportError, TransportEvent,
    log_msg,
};
use std::time::{Duration, Instant};

// --- IFR/IER bit masks ---
const IRQ_CA2: u8 = 0x01;
const IRQ_CA1: u8 = 0x02;
const IRQ_SR: u8 = 0x04;
const IRQ_CB2: u8 = 0x08;
const IRQ_CB1: u8 = 0x10;
const IRQ_T2: u8 = 0x20;
const IRQ_T1: u8 = 0x40;
const IRQ_ANY: u8 = 0x80;

// --- ACR masks ---
const ACR_SR_MODE_MASK: u8 = 0x1C;
const SR_MODE_DISABLED: u8 = 0x00; // ACR bits 4–2 = 000
const SR_MODE_IN_T2: u8 = 0x04; // 001: shift in under T2
const SR_MODE_IN_PHI2: u8 = 0x08; // 010: shift in under PHI2
const SR_MODE_IN_EXT: u8 = 0x0C; // 011: shift in under CB1 (external)
const SR_MODE_OUT_FREE_T2: u8 = 0x10; // 100: shift out free-running at T2 rate
const SR_MODE_OUT_T2: u8 = 0x14; // 101: shift out under T2
const SR_MODE_OUT_PHI2: u8 = 0x18; // 110: shift out under PHI2
const SR_MODE_OUT_EXT: u8 = 0x1C; // 111: shift out under CB1 (external)
const ACR_T1_PB7_OUTPUT: u8 = 0x80; // Timer 1 square wave output mode
const ACR_T2_PB6_COUNT: u8 = 0x20; // Timer 2 pulse count mode
const ACR_PA_LATCH_ENABLE: u8 = 0x01; // bit 0: latch IRA on CA1 active edge
const ACR_PB_LATCH_ENABLE: u8 = 0x02; // bit 1: latch IRB on CB1 active edge

// --- PCR masks ---
const PCR_CA1_EDGE: u8 = 0x01;
const PCR_CA2_MASK: u8 = 0x0E;
const PCR_CB1_EDGE: u8 = 0x10;
const PCR_CB2_MASK: u8 = 0xE0;

// --- Timer 1 modes ---
#[allow(dead_code)]
const T1_MODE_ONE_SHOT: u8 = 0x00; // reserved for explicit mode comparison
const T1_MODE_FREE_RUN: u8 = 0x40;

/// How long an SR access waits for the exclusive peer's Shift Reply before giving up.
const SHIFT_REPLY_TIMEOUT: Duration = Duration::from_millis(100);

/// The VIA's connection to its peripherals.
enum Peer {
    /// No transport attached.
    None,
    /// Any number of peers over a multipoint transport (`ascii` or `binary`).
    Multipoint(ProtocolManager<ViaProtocolMessage>),
    /// One peer over a `pipe:` transport (`exclusive`).
    Exclusive(ExclusivePeer),
}

/// The single peer of an `exclusive` VIA, and its session state.
struct ExclusivePeer {
    transport: Box<dyn Transport>,
    relay: ChannelRelay<u8>,
    encoder: Box<dyn ProtocolMessageEncoder<ViaProtocolMessage>>,
    decoder: Box<dyn ProtocolMessageDecoder<ViaProtocolMessage>>,
    /// True between the peer's Hello and its Goodbye (or the pipe closing).
    in_session: bool,
    /// Late Shift Replies still owed for timed-out or abandoned shifts, to be dropped.
    replies_to_discard: u32,
    /// Reused buffer for one encoded message.
    out: Vec<u8>,
}

impl ExclusivePeer {
    /// Sends `message` to the peer, in one `send_bytes` call so that it is never split, if
    /// the peer is in session. Returns whether it was sent.
    fn send(&mut self, message: &ViaProtocolMessage) -> bool {
        if self.in_session {
            self.out.clear();
            self.encoder.encode(message, &mut self.out);
            // A full ring drops the whole message; the transport's reporter counts the drop.
            self.transport.send_bytes(&self.out)
        } else {
            false
        }
    }

    /// Decodes every byte waiting in the relay.
    fn receive(&mut self) -> Vec<ViaProtocolMessage> {
        let mut messages = Vec::new();
        let decoder = &mut self.decoder;
        self.relay.drain_into(|b| {
            if let Some(message) = decoder.feed(b) {
                messages.push(message);
            }
        });
        messages
    }
}

/// A shift register byte exchange with the exclusive peer, in progress.
#[derive(Debug, Clone, Copy)]
struct PendingShift {
    shifting_out: bool,
    /// Mode `100`: completes without a reply or IFR2, and starts the next rotation.
    free_running: bool,
    /// Emulated cycles left before the hardware's shift duration has elapsed.
    cycles_left: u32,
    /// `None` while the reply is due; `Some(data)` once known (`Some(None)`: not driven).
    reply: Option<Option<u8>>,
    /// When `tick` first found the duration over and the reply still due; the reply timeout
    /// runs from here, so firmware that polls IFR2 doesn't wait forever on a silent peer.
    overdue_since: Option<Instant>,
}

/// WDC 65C22 Versatile Interface Adapter.
pub struct Via6522 {
    name: &'static str,
    address: u16,
    protocol: ViaProtocol,
    peer: Peer,
    /// Reports peer protocol errors as device events; `None` drops them.
    error_sender: Option<ErrorSender>,

    // --- Port registers ---
    /// Output register B — written bits drive output pins on port B.
    orb: u8,
    /// Output register A — written bits drive output pins on port A.
    ora: u8,
    /// Data direction register B — 1=output, 0=input.
    ddrb: u8,
    /// Data direction register A — 1=output, 0=input.
    ddra: u8,
    /// Live input state of port B pins (updated by peripheral messages).
    input_b: u8,
    /// Live input state of port A pins (updated by peripheral messages).
    input_a: u8,
    /// IRA latch: port A value captured at the last CA1 active edge (used when ACR bit 0 set).
    ira_latch: u8,
    /// IRB latch: port B value captured at the last CB1 active edge (used when ACR bit 1 set).
    irb_latch: u8,

    // --- Timer 1 ---
    /// Timer 1 counter (16-bit, decrements each cycle).
    t1_counter: u16,
    /// Timer 1 latch (reload value for free-run mode).
    t1_latch: u16,
    /// True when timer 1 is actively counting.
    t1_running: bool,
    /// Current PB7 toggle state (toggled on T1 underflow when ACR enables it).
    t1_pb7: bool,

    // --- Timer 2 ---
    /// Timer 2 counter (16-bit).
    t2_counter: u16,
    /// Timer 2 latch low byte (written to offset 8 before loading).
    t2_latch_lo: u8,
    /// Timer 2 latch high byte; needed to reload T2 for free-running SR mode.
    t2_latch_hi: u8,
    /// True when timer 2 is actively counting.
    t2_running: bool,
    /// True when T2 will fire IRQ on its next underflow; cleared on underflow, re-armed on T2CH write.
    t2_irq_armed: bool,

    // --- Shift register ---
    /// Shift register data byte.
    sr: u8,
    /// Counts down a shift operation; starts at 8, stops at 0
    sr_count: u8,
    /// True when shifting out (toward peripheral); false when shifting in.
    sr_shifting_out: bool,
    /// True when free-running mode under T2 control; T2 should be restarted at next tick
    sr_t2_restart: bool,
    /// True if the clock source is external
    sr_external: bool,
    /// The byte exchange in progress with an exclusive peer (internal-clock modes only).
    shift: Option<PendingShift>,
    /// How long an SR access waits for a Shift Reply; a field so tests can shorten it.
    reply_timeout: Duration,

    // --- Control and interrupt registers ---
    /// Auxiliary control register.
    acr: u8,
    /// Peripheral control register.
    pcr: u8,
    /// Interrupt flag register (bits 0–6; bit 7 computed).
    ifr: u8,
    /// Interrupt enable register (bits 0–6).
    ier: u8,

    // --- Control signal state ---
    /// CA1 input line state.
    ca1: bool,
    /// CA2 input/output line state.
    ca2: bool,
    /// CB1 input line state.
    cb1: bool,
    /// CB2 input/output line state.
    cb2: bool,

    /// Sender for structured diagnostic messages (e.g. `reset()`).
    log_sender: LogSender,
}

impl Via6522 {
    /// Creates a new `Via6522` in reset state.
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            address: 0,
            protocol: ViaProtocol::Ascii,
            peer: Peer::None,
            error_sender: None,
            orb: 0,
            ora: 0,
            ddrb: 0,
            ddra: 0,
            input_b: 0,
            input_a: 0,
            ira_latch: 0,
            irb_latch: 0,
            t1_counter: 0,
            t1_latch: 0,
            t1_running: false,
            t1_pb7: false,
            t2_counter: 0,
            t2_latch_lo: 0,
            t2_latch_hi: 0,
            t2_running: false,
            t2_irq_armed: false,
            sr: 0,
            sr_count: 0,
            sr_shifting_out: false,
            sr_t2_restart: false,
            sr_external: false,
            shift: None,
            reply_timeout: SHIFT_REPLY_TIMEOUT,
            acr: 0,
            pcr: 0,
            ifr: 0,
            ier: 0,
            ca1: false,
            ca2: false,
            cb1: false,
            cb2: false,
            log_sender: LogSender::default(),
        }
    }

    /// Sets the address at which this device is registered on the bus.
    pub fn with_address(mut self, address: u16) -> Self {
        self.address = address;
        self
    }

    /// Installs a log sender for diagnostic messages (e.g. `reset()`).
    pub fn set_log_sender(&mut self, sender: LogSender) {
        self.log_sender = sender;
    }

    /// Installs a sender for device events, used to report peer protocol errors.
    pub fn set_error_sender(&mut self, sender: ErrorSender) {
        self.error_sender = Some(sender);
    }

    /// Sets the protocol to use in communication with peripherals. A
    /// [`ProtocolMessageEncoding`] converts to the matching multipoint protocol.
    pub fn with_protocol(mut self, protocol: impl Into<ViaProtocol>) -> Self {
        self.protocol = protocol.into();
        self
    }

    /// Attaches a multipoint transport and its paired tagged relay, for the `ascii` and
    /// `binary` protocols. All attached transports receive every port and control-signal state
    /// change; any number of peripherals may be connected simultaneously.
    ///
    /// An `exclusive` VIA uses [`attach_exclusive_transport`](Self::attach_exclusive_transport)
    /// instead; called on one, this falls back to the binary encoding.
    pub fn attach_transport(
        &mut self,
        transport: Box<dyn Transport>,
        relay: ChannelRelay<TransportEvent>,
    ) {
        debug_assert!(
            self.protocol != ViaProtocol::Exclusive,
            "an exclusive VIA needs attach_exclusive_transport"
        );
        let encoding = self
            .protocol
            .multipoint_encoding()
            .unwrap_or(ProtocolMessageEncoding::Binary);
        self.peer = Peer::Multipoint(ProtocolManager::new(
            encoding,
            transport,
            relay,
            via::new_encoder,
            via::new_decoder,
        ))
    }

    /// Attaches the single peer of the `exclusive` protocol: a point-to-point transport (a
    /// `pipe:` in configuration) and its byte relay. Sets the protocol to `exclusive`.
    ///
    /// The VIA sends the peer nothing until the peer sends Hello.
    pub fn attach_exclusive_transport(
        &mut self,
        transport: Box<dyn Transport>,
        relay: ChannelRelay<u8>,
    ) {
        self.protocol = ViaProtocol::Exclusive;
        self.peer = Peer::Exclusive(ExclusivePeer {
            transport,
            relay,
            encoder: via::new_exclusive_encoder(),
            decoder: via::new_exclusive_decoder(),
            in_session: false,
            replies_to_discard: 0,
            out: Vec::with_capacity(2),
        });
    }

    /// Reports a peer protocol error as a device event.
    fn report_protocol_error(&self, message: &str) {
        if let Some(sender) = &self.error_sender {
            let _ = sender.send(DeviceEvent::TransportError {
                device: self.identity(),
                error: TransportError::Protocol(message.to_string()),
            });
        }
    }

    // --- IFR helpers ---

    fn set_ifr(&mut self, bits: u8) {
        self.ifr |= bits & 0x7F;
    }

    fn clear_ifr(&mut self, bits: u8) {
        self.ifr &= !(bits & 0x7F);
    }

    fn ifr_read(&self) -> u8 {
        if self.ifr & self.ier & 0x7F != 0 {
            self.ifr | IRQ_ANY
        } else {
            self.ifr & !IRQ_ANY
        }
    }

    // --- Port read helpers ---

    /// Reads the effective state of port B: output pins from ORB, input pins from input_b or
    /// irb_latch when PB latch enable (ACR bit 1) is set. PB7 reflects the T1 toggle state
    /// when ACR enables T1 PB7 output.
    fn read_port_b(&self) -> u8 {
        // Fix (issue #99): square wave output mode takes priority over input/output mode
        // selected by DDRB bit 7.
        let input = if self.acr & ACR_PB_LATCH_ENABLE != 0 {
            self.irb_latch
        } else {
            self.input_b
        };
        let mut orb = (self.orb & self.ddrb) | (input & !self.ddrb);
        if self.acr & ACR_T1_PB7_OUTPUT != 0 {
            orb = (orb & 0x7f) | if self.t1_pb7 { 0x80 } else { 0 };
        }
        orb
    }

    /// Reads the effective state of port A: output pins from ORA, input pins from input_a or
    /// ira_latch when PA latch enable (ACR bit 0) is set.
    fn read_port_a(&self) -> u8 {
        let input = if self.acr & ACR_PA_LATCH_ENABLE != 0 {
            self.ira_latch
        } else {
            self.input_a
        };
        (self.ora & self.ddra) | (input & !self.ddra)
    }

    fn current_state(&mut self) -> Vec<ViaProtocolMessage> {
        let port_a = self.read_port_a();
        let port_b = self.read_port_b();
        let messages: Vec<ViaProtocolMessage> = vec![
            ViaProtocolMessage::PortState {
                port: b'A',
                port_state: port_a,
            },
            ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: self.ca1,
                c2_state: self.ca2,
            },
            ViaProtocolMessage::PortState {
                port: b'B',
                port_state: port_b,
            },
            ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state: self.cb1,
                c2_state: self.cb2,
            },
        ];
        messages
    }

    fn send_to_all(&mut self, message: ViaProtocolMessage) {
        match &mut self.peer {
            Peer::None => {}
            Peer::Multipoint(pm) => pm.send_to_all(&message),
            Peer::Exclusive(peer) => {
                peer.send(&message);
            }
        }
    }

    /// Sends state the peer itself set back to it: to every multipoint peer, which includes the
    /// one that set it, but never to an exclusive peer.
    fn echo(&mut self, message: ViaProtocolMessage) {
        if let Peer::Multipoint(pm) = &mut self.peer {
            pm.send_to_all(&message);
        }
    }

    fn send_state_to_all(&mut self, messages: Vec<ViaProtocolMessage>) {
        match &mut self.peer {
            Peer::None => {}
            Peer::Multipoint(pm) => pm.send_all_to_all(&messages),
            Peer::Exclusive(peer) => {
                for message in &messages {
                    peer.send(message);
                }
            }
        }
    }

    /// Applies whatever the peer has sent. `tick` calls this twice per cycle, so the check for
    /// pending input stays small enough to inline and the work is out of line.
    #[inline]
    fn poll_transports(&mut self) {
        let pending = match &self.peer {
            Peer::None => false,
            Peer::Multipoint(pm) => pm.has_pending(),
            Peer::Exclusive(peer) => !peer.relay.is_empty(),
        };
        if pending {
            self.service_peer();
        }
    }

    #[inline(never)]
    fn service_peer(&mut self) {
        match &mut self.peer {
            Peer::None => {}
            Peer::Multipoint(_) => {
                let state = self.current_state();
                let Peer::Multipoint(pm) = &mut self.peer else {
                    unreachable!()
                };
                let messages = pm.poll_transport(&state);
                for message in messages {
                    self.apply_message(message);
                }
            }
            Peer::Exclusive(peer) => {
                let messages = peer.receive();
                for message in messages {
                    self.apply_message(message);
                }
            }
        }
    }

    /// Ends the exclusive peer's session if its pipe has closed. Called once per `tick`: the
    /// check is a dynamic call, too costly for every half-cycle's poll.
    #[inline]
    fn check_peer_connected(&mut self) {
        if let Peer::Exclusive(peer) = &self.peer
            && peer.in_session
            && !peer.transport.is_connected()
        {
            self.end_session();
        }
    }

    /// Returns the exclusive peer, if the VIA has one.
    fn exclusive_peer(&mut self) -> Option<&mut ExclusivePeer> {
        match &mut self.peer {
            Peer::Exclusive(peer) => Some(peer),
            _ => None,
        }
    }

    /// Hello from the exclusive peer: starts a session, or restarts one, and sends the state.
    ///
    /// A shift still waiting for a reply completes as "not driven": a restarted peer never saw
    /// its request.
    fn start_session(&mut self) {
        if let Some(peer) = self.exclusive_peer() {
            peer.in_session = true;
            peer.replies_to_discard = 0;
            self.abandon_shift_reply();
            let state = self.current_state();
            self.send_state_to_all(state);
        }
    }

    /// Goodbye from the exclusive peer, or its pipe closing: ends the session. A shift still
    /// waiting for a reply completes as "not driven".
    fn end_session(&mut self) {
        if let Some(peer) = self.exclusive_peer() {
            peer.in_session = false;
            peer.replies_to_discard = 0;
            self.abandon_shift_reply();
        }
    }

    /// Treats the pending shift's reply, if still due, as "not driven".
    fn abandon_shift_reply(&mut self) {
        if let Some(shift) = &mut self.shift
            && shift.reply.is_none()
        {
            shift.reply = Some(None);
        }
    }

    /// Applies a Shift Reply from the exclusive peer.
    fn apply_shift_reply(&mut self, data: Option<u8>) {
        if let Some(peer) = self.exclusive_peer()
            && peer.replies_to_discard > 0
        {
            peer.replies_to_discard -= 1;
            return;
        }
        match &mut self.shift {
            Some(shift) if shift.reply.is_none() => {
                if shift.shifting_out && data.is_some() {
                    shift.reply = Some(None);
                    self.report_protocol_error("bus conflict: the peer drove a shift-out reply");
                } else {
                    shift.reply = Some(data);
                }
            }
            _ => self.report_protocol_error("shift reply with no shift pending"),
        }
    }

    fn update_port_a(&mut self, value: u8) {
        let old = self.input_a;
        let old_port_a = self.read_port_a();
        self.input_a = value;
        if old != value {
            // CA1 latches on configured edge.
            let pos_edge = self.pcr & PCR_CA1_EDGE != 0;
            let triggered = if pos_edge {
                (old & !value) != 0 || (!old & value) != 0
            } else {
                true
            };
            if triggered {
                self.set_ifr(IRQ_CA1);
            }
            // Broadcast the DDR-composed level, not the raw input: bits configured as VIA
            // outputs are driven by ORA and must not echo a peripheral's own pull back to it.
            let new_port_a = self.read_port_a();
            if old_port_a != new_port_a {
                self.echo(ViaProtocolMessage::PortState {
                    port: b'A',
                    port_state: new_port_a,
                });
            }
        }
    }

    fn reset_port_a(&mut self, port_mask: u8) {
        self.update_port_a(self.input_a & !port_mask);
    }

    fn set_port_a(&mut self, port_mask: u8) {
        self.update_port_a(self.input_a | port_mask);
    }

    fn update_ca1(&mut self, state: bool) -> bool {
        let pos_edge = self.pcr & PCR_CA1_EDGE != 0;
        let changed = self.ca1 != state;
        if changed && state == pos_edge {
            self.set_ifr(IRQ_CA1);
            // Capture IRA latch on CA1 active edge when PA latch enable is set.
            if self.acr & ACR_PA_LATCH_ENABLE != 0 {
                self.ira_latch = self.input_a;
            }
            // CA1 active edge releases CA2 handshake output.
            let ca2_mode = (self.pcr & PCR_CA2_MASK) >> 1;
            if ca2_mode == 4 && !self.ca2 {
                self.ca2 = true;
                self.send_to_all(ViaProtocolMessage::SetCtrl {
                    port: b'A',
                    set_c1: false,
                    set_c2: true,
                });
            }
        }
        self.ca1 = state;
        changed
    }

    fn update_ca2(&mut self, state: bool) -> bool {
        let ca2_mode = (self.pcr & PCR_CA2_MASK) >> 1;
        let changed = self.ca2 != state;
        if ca2_mode < 4 {
            // input modes
            let pos_edge = ca2_mode & 0x02 != 0;
            if changed && state == pos_edge {
                self.set_ifr(IRQ_CA2);
            }
            self.ca2 = state;
        }
        changed
    }

    fn update_port_a_ctrl(&mut self, c1_state: bool, c2_state: bool) {
        let changed = self.update_ca1(c1_state) | self.update_ca2(c2_state);
        if changed {
            self.echo(ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state,
                c2_state,
            });
        }
    }

    fn reset_port_a_ctrl(&mut self, reset_c1: bool, reset_c2: bool) {
        let mut changed = false;
        if reset_c1 {
            changed = self.update_ca1(false);
        }
        if reset_c2 {
            changed |= self.update_ca2(false);
        }
        if changed {
            self.echo(ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: self.ca1,
                c2_state: self.ca2,
            });
        }
    }

    fn set_port_a_ctrl(&mut self, set_c1: bool, set_c2: bool) {
        let mut changed = false;
        if set_c1 {
            changed = self.update_ca1(true);
        }
        if set_c2 {
            changed |= self.update_ca2(true);
        }
        if changed {
            self.echo(ViaProtocolMessage::CtrlState {
                port: b'A',
                c1_state: self.ca1,
                c2_state: self.ca2,
            });
        }
    }

    fn update_port_b(&mut self, value: u8) {
        let old = self.input_b;
        let old_port_b = self.read_port_b();
        self.input_b = value;
        if old != value {
            let pos_edge = self.pcr & PCR_CB1_EDGE != 0;
            let triggered = if pos_edge {
                (!old & value) != 0
            } else {
                (old & !value) != 0
            };
            if triggered {
                self.set_ifr(IRQ_CB1);
            }
            // Broadcast the DDR-composed level, not the raw input: bits configured as VIA
            // outputs are driven by ORB and must not echo a peripheral's own pull back to it.
            let new_port_b = self.read_port_b();
            if old_port_b != new_port_b {
                self.echo(ViaProtocolMessage::PortState {
                    port: b'B',
                    port_state: new_port_b,
                });
            }
        }
        // T2 pulse-counting mode: count negative PB6 transitions.
        if self.acr & ACR_T2_PB6_COUNT != 0 && self.t2_running {
            let old_pb6 = (old >> 6) & 1 != 0;
            let new_pb6 = (value >> 6) & 1 != 0;
            if old_pb6 && !new_pb6 {
                let (new_counter, wrapped) = self.t2_counter.overflowing_sub(1);
                if wrapped || new_counter == 0 {
                    if self.t2_irq_armed {
                        self.set_ifr(IRQ_T2);
                        self.t2_irq_armed = false;
                    }
                    self.t2_counter = new_counter; // wraps naturally to 0xFFFF; counter keeps running
                } else {
                    self.t2_counter = new_counter;
                }
            }
        }
    }

    fn reset_port_b(&mut self, port_mask: u8) {
        self.update_port_b(self.input_b & !port_mask);
    }

    fn set_port_b(&mut self, port_mask: u8) {
        self.update_port_b(self.input_b | port_mask);
    }

    fn update_cb1(&mut self, state: bool) -> bool {
        if matches!(self.sr_mode(), SR_MODE_IN_EXT | SR_MODE_OUT_EXT) {
            self.sr_update(state);
            false
        } else if self.cb1 != state {
            self.cb1 = state;
            let pos_edge = self.pcr & PCR_CB1_EDGE != 0;
            if state == pos_edge {
                self.set_ifr(IRQ_CB1);
                // Capture IRB latch on CB1 active edge when PB latch enable is set.
                if self.acr & ACR_PB_LATCH_ENABLE != 0 {
                    self.irb_latch = self.input_b;
                }
                // CB1 active edge releases CB2 handshake output.
                let cb2_mode = (self.pcr & PCR_CB2_MASK) >> 5;
                if cb2_mode == 4 && !self.cb2 {
                    self.cb2 = true;
                    self.send_to_all(ViaProtocolMessage::SetCtrl {
                        port: b'B',
                        set_c1: false,
                        set_c2: true,
                    });
                }
            }
            true
        } else {
            false
        }
    }

    fn update_cb2(&mut self, state: bool) -> bool {
        let mode = self.sr_mode();
        if !matches!(mode, SR_MODE_DISABLED) {
            if matches!(mode, SR_MODE_IN_T2 | SR_MODE_IN_PHI2 | SR_MODE_IN_EXT) {
                let changed = self.cb2 != state;
                self.cb2 = state;
                changed
            } else {
                false
            }
        } else {
            let cb2_mode = (self.pcr & PCR_CB2_MASK) >> 5;
            if cb2_mode < 4 && self.cb2 != state {
                // input modes only
                self.cb2 = state;
                let pos_edge = cb2_mode & 0x02 != 0;
                if state == pos_edge {
                    self.set_ifr(IRQ_CB2);
                }
                true
            } else {
                false
            }
        }
    }

    fn update_port_b_ctrl(&mut self, c1_state: bool, c2_state: bool) {
        let changed = self.update_cb1(c1_state) | self.update_cb2(c2_state);
        if changed {
            self.echo(ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state,
                c2_state,
            });
        }
    }

    fn reset_port_b_ctrl(&mut self, reset_c1: bool, reset_c2: bool) {
        let mut changed = false;
        if reset_c1 {
            changed = self.update_cb1(false);
        }
        if reset_c2 {
            changed |= self.update_cb2(false);
        }
        if changed {
            self.echo(ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state: self.cb1,
                c2_state: self.cb2,
            });
        }
    }

    fn set_port_b_ctrl(&mut self, set_c1: bool, set_c2: bool) {
        let mut changed = false;
        if set_c1 {
            changed = self.update_cb1(true);
        }
        if set_c2 {
            changed |= self.update_cb2(true);
        }
        if changed {
            self.echo(ViaProtocolMessage::CtrlState {
                port: b'B',
                c1_state: self.cb1,
                c2_state: self.cb2,
            });
        }
    }

    fn apply_message(&mut self, msg: ViaProtocolMessage) {
        match msg {
            ViaProtocolMessage::PortState { port, port_state } => {
                if port == b'A' {
                    self.update_port_a(port_state);
                } else {
                    self.update_port_b(port_state);
                }
            }
            ViaProtocolMessage::ResetPort {
                port,
                port_mask,
                reset_c1,
                reset_c2,
            } => {
                if port == b'A' {
                    self.reset_port_a(port_mask);
                    self.reset_port_a_ctrl(reset_c1, reset_c2);
                } else {
                    self.reset_port_b(port_mask);
                    self.reset_port_b_ctrl(reset_c1, reset_c2);
                }
            }
            ViaProtocolMessage::SetPort {
                port,
                port_mask,
                set_c1,
                set_c2,
            } => {
                if port == b'A' {
                    self.set_port_a(port_mask);
                    self.set_port_a_ctrl(set_c1, set_c2);
                } else {
                    self.set_port_b(port_mask);
                    self.set_port_b_ctrl(set_c1, set_c2);
                }
            }
            ViaProtocolMessage::CtrlState {
                port,
                c1_state,
                c2_state,
            } => {
                if port == b'A' {
                    self.update_port_a_ctrl(c1_state, c2_state);
                } else {
                    self.update_port_b_ctrl(c1_state, c2_state);
                }
            }
            ViaProtocolMessage::ResetCtrl {
                port,
                reset_c1,
                reset_c2,
            } => {
                if port == b'A' {
                    self.reset_port_a_ctrl(reset_c1, reset_c2);
                } else {
                    self.reset_port_b_ctrl(reset_c1, reset_c2);
                }
            }
            ViaProtocolMessage::SetCtrl {
                port,
                set_c1,
                set_c2,
            } => {
                if port == b'A' {
                    self.set_port_a_ctrl(set_c1, set_c2);
                } else {
                    self.set_port_b_ctrl(set_c1, set_c2);
                }
            }
            // Only the exclusive decoder produces the session and shift messages.
            ViaProtocolMessage::Hello => self.start_session(),
            ViaProtocolMessage::Goodbye => self.end_session(),
            ViaProtocolMessage::ShiftReply { data } => self.apply_shift_reply(data),
            // VIA → peer messages, which the exclusive decoder never produces.
            ViaProtocolMessage::ShiftOut { .. }
            | ViaProtocolMessage::ShiftIn
            | ViaProtocolMessage::ShiftOutFree { .. } => {}
        }
    }

    fn sr_mode(&self) -> u8 {
        self.acr & ACR_SR_MODE_MASK
    }

    /// Asserts CA2 low (handshake) or pulses it low then high (pulse) after an ORA access.
    /// Does nothing if CA2 is not in an output mode that responds to ORA access (modes 100/101).
    fn assert_ca2_handshake_or_pulse(&mut self) {
        let ca2_mode = (self.pcr & PCR_CA2_MASK) >> 1;
        match ca2_mode {
            4 if self.ca2 => {
                // handshake: assert low; released by CA1 active edge
                self.ca2 = false;
                self.send_to_all(ViaProtocolMessage::ResetCtrl {
                    port: b'A',
                    reset_c1: false,
                    reset_c2: true,
                });
            }
            5 => {
                // pulse: low then immediately high
                self.send_to_all(ViaProtocolMessage::ResetCtrl {
                    port: b'A',
                    reset_c1: false,
                    reset_c2: true,
                });
                self.send_to_all(ViaProtocolMessage::SetCtrl {
                    port: b'A',
                    set_c1: false,
                    set_c2: true,
                });
            }
            _ => {}
        }
    }

    /// Asserts CB2 low (handshake) or pulses it low then high (pulse) after an ORB write.
    /// Does nothing if CB2 is not in an output mode that responds to ORB write (modes 100/101).
    fn assert_cb2_handshake_or_pulse(&mut self) {
        let cb2_mode = (self.pcr & PCR_CB2_MASK) >> 5;
        match cb2_mode {
            4 if self.cb2 => {
                // handshake: assert low; released by CB1 active edge
                self.cb2 = false;
                self.send_to_all(ViaProtocolMessage::ResetCtrl {
                    port: b'B',
                    reset_c1: false,
                    reset_c2: true,
                });
            }
            5 => {
                // pulse: low then immediately high
                self.send_to_all(ViaProtocolMessage::ResetCtrl {
                    port: b'B',
                    reset_c1: false,
                    reset_c2: true,
                });
                self.send_to_all(ViaProtocolMessage::SetCtrl {
                    port: b'B',
                    set_c1: false,
                    set_c2: true,
                });
            }
            _ => {}
        }
    }

    fn sr_update(&mut self, rising: bool) {
        if self.sr_count == 0 {
            return;
        };
        if !rising {
            if !self.sr_external {
                self.send_to_all(ViaProtocolMessage::ResetCtrl {
                    port: b'B',
                    reset_c1: true,
                    reset_c2: false,
                });
            }
            if self.sr_shifting_out {
                let bit = (self.sr >> (self.sr_count - 1)) & 1 != 0;
                self.cb2 = bit;
                if bit {
                    self.send_to_all(ViaProtocolMessage::SetCtrl {
                        port: b'B',
                        set_c1: false,
                        set_c2: true,
                    });
                } else {
                    self.send_to_all(ViaProtocolMessage::ResetCtrl {
                        port: b'B',
                        reset_c1: false,
                        reset_c2: true,
                    });
                }
            }
        }
        if rising {
            if !self.sr_external {
                self.send_to_all(ViaProtocolMessage::SetCtrl {
                    port: b'B',
                    set_c1: true,
                    set_c2: false,
                });
            }
            if !self.sr_shifting_out {
                let bit = self.cb2;
                let mask = 1u8 << (self.sr_count - 1);
                if bit {
                    self.sr |= mask;
                } else {
                    self.sr &= !mask;
                }
            }
            self.sr_count -= 1;
            let t2_ctrl = matches!(
                self.sr_mode(),
                SR_MODE_IN_T2 | SR_MODE_OUT_T2 | SR_MODE_OUT_FREE_T2
            );
            if self.sr_count == 0 {
                // Free-running mode never asserts IRQ (per datasheet).
                if !matches!(self.sr_mode(), SR_MODE_OUT_FREE_T2) {
                    self.set_ifr(IRQ_SR);
                }
                if t2_ctrl {
                    self.t2_running = false;
                    self.t2_counter = 0xffff;
                    if matches!(self.sr_mode(), SR_MODE_OUT_FREE_T2) {
                        self.sr_t2_restart = true;
                    }
                }
            } else if t2_ctrl {
                self.t2_counter = ((self.t2_latch_hi as u16) << 8) | self.t2_latch_lo as u16;
                self.sr_update(false);
            }
        }
    }

    fn sr_start(&mut self) {
        if self.protocol == ViaProtocol::Exclusive {
            self.sr_start_exclusive();
        } else {
            self.sr_start_edges();
        }
    }

    /// Starts a shift on an exclusive VIA. In the internal-clock modes the shift is one byte
    /// exchange with the peer; the external-clock modes, and a VIA with no peer attached, use
    /// the edge path for now.
    fn sr_start_exclusive(&mut self) {
        // Finish the previous shift first, whatever the mode is now, so that firmware that turns
        // the SR off before collecting its last byte still gets it.
        if self.shift.is_some() {
            self.finish_shift_now();
        }
        let mode = self.sr_mode();
        match mode {
            SR_MODE_DISABLED => self.clear_ifr(IRQ_SR),
            SR_MODE_IN_EXT | SR_MODE_OUT_EXT => self.sr_start_edges(),
            _ => {
                self.clear_ifr(IRQ_SR);
                self.begin_exchange(mode);
            }
        }
    }

    /// Starts a byte exchange with the exclusive peer in internal-clock mode `mode`.
    fn begin_exchange(&mut self, mode: u8) {
        let cycles_left = if matches!(mode, SR_MODE_IN_PHI2 | SR_MODE_OUT_PHI2) {
            16
        } else {
            16 * (self.t2_latch_lo as u32 + 2)
        };
        let free_running = mode == SR_MODE_OUT_FREE_T2;
        let shifting_out = mode >= SR_MODE_OUT_FREE_T2;
        self.cb1 = true;
        let message = if free_running {
            ViaProtocolMessage::ShiftOutFree { data: self.sr }
        } else if shifting_out {
            ViaProtocolMessage::ShiftOut { data: self.sr }
        } else {
            ViaProtocolMessage::ShiftIn
        };
        let sent = self
            .exclusive_peer()
            .is_some_and(|peer| peer.send(&message));
        // Out of session, or with the pipe's ring full, no reply can come: not driven at once.
        // Free-running rotations never take a reply.
        let reply = if sent && !free_running {
            None
        } else {
            Some(None)
        };
        self.shift = Some(PendingShift {
            shifting_out,
            free_running,
            cycles_left,
            reply,
            overdue_since: None,
        });
    }

    /// Counts down the pending exchange's duration, completing it once the duration has
    /// elapsed and the reply is known. Out of line: `tick` only calls it while a shift is
    /// pending.
    #[inline(never)]
    fn tick_shift(&mut self, cycles: u32) {
        let Some(shift) = &mut self.shift else {
            return;
        };
        shift.cycles_left = shift.cycles_left.saturating_sub(cycles);
        if shift.cycles_left > 0 {
            return;
        }
        if shift.reply.is_some() {
            self.complete_shift(true);
        } else {
            let now = Instant::now();
            let since = *shift.overdue_since.get_or_insert(now);
            if now.duration_since(since) >= self.reply_timeout {
                self.time_out_shift_reply();
                self.complete_shift(true);
            }
        }
    }

    /// Completes the pending shift now, waiting for its reply if it is still due.
    fn finish_shift_now(&mut self) {
        if self.shift.is_some_and(|shift| shift.reply.is_none()) {
            self.wait_for_shift_reply();
        }
        // The SR access that finished it starts the next shift itself.
        self.complete_shift(false);
    }

    /// Completes the pending shift with its known reply. In free-running mode, `rotate` starts
    /// the next rotation.
    fn complete_shift(&mut self, rotate: bool) {
        let Some(shift) = self.shift.take() else {
            return;
        };
        if shift.shifting_out {
            self.cb2 = self.sr & 1 != 0;
        } else {
            match shift.reply.flatten() {
                Some(data) => {
                    self.sr = data;
                    self.cb2 = data & 1 != 0;
                }
                // Nothing drove the data line: every bit reads the level CB2 holds.
                None => self.sr = if self.cb2 { 0xFF } else { 0x00 },
            }
        }
        if shift.free_running {
            // Free-running mode never sets IFR2; the next rotation starts at once.
            if rotate && self.sr_mode() == SR_MODE_OUT_FREE_T2 {
                self.begin_exchange(SR_MODE_OUT_FREE_T2);
            }
        } else {
            self.set_ifr(IRQ_SR);
        }
    }

    /// Waits, with emulated time stopped, until the pending shift's reply is known, applying
    /// every message the peer sends meanwhile in order. Gives up after `reply_timeout`: the
    /// error is reported, the shift completes as not driven, and the late reply is discarded.
    #[inline(never)]
    fn wait_for_shift_reply(&mut self) {
        let deadline = Instant::now() + self.reply_timeout;
        loop {
            // A closed pipe ends the session, which completes the shift as not driven.
            self.check_peer_connected();
            if let Some(peer) = self.exclusive_peer()
                && !peer.relay.is_empty()
            {
                let messages = peer.receive();
                for message in messages {
                    self.apply_message(message);
                }
            }
            if !self.shift.is_some_and(|shift| shift.reply.is_none()) {
                return;
            }
            if Instant::now() >= deadline {
                self.time_out_shift_reply();
                return;
            }
            std::thread::yield_now();
        }
    }

    /// Gives up on the pending shift's reply: reports the timeout, treats the shift as not
    /// driven, and arranges for the late reply to be discarded.
    fn time_out_shift_reply(&mut self) {
        self.abandon_shift_reply();
        if let Some(peer) = self.exclusive_peer() {
            peer.replies_to_discard += 1;
        }
        let message = format!(
            "no shift reply within {} ms",
            self.reply_timeout.as_millis()
        );
        self.report_protocol_error(&message);
    }

    /// Starts a shift on the edge path: the multipoint protocols, and an exclusive VIA's
    /// external-clock modes.
    fn sr_start_edges(&mut self) {
        self.clear_ifr(IRQ_SR);
        let mode = self.sr_mode();
        if mode != SR_MODE_DISABLED {
            self.sr_count = 8;
            self.cb1 = true;
            self.sr_shifting_out = mode >= SR_MODE_OUT_FREE_T2;
            self.sr_external = matches!(mode, SR_MODE_IN_EXT | SR_MODE_OUT_EXT);
            if matches!(mode, SR_MODE_IN_T2 | SR_MODE_OUT_T2 | SR_MODE_OUT_FREE_T2) {
                self.t2_counter = ((self.t2_latch_hi as u16) << 8) | self.t2_latch_lo as u16;
                self.t2_running = true;
                self.sr_update(false);
            }
        }
    }

    // NOTE: Correct underflow behavior requires cycles == 1. When cycles > 1,
    // overflowing_sub may skip past zero without triggering the underflow condition
    // if the decrement exceeds the remaining count. IoDevice::tick() always passes
    // cycles = 1 in practice, but callers must not pass larger values.
    fn tick_timer_1(&mut self, cycles: u32) {
        if self.t1_running {
            let (new_counter, wrapped) = self.t1_counter.overflowing_sub(cycles as u16);
            if wrapped || new_counter == 0 {
                self.set_ifr(IRQ_T1);
                if self.acr & ACR_T1_PB7_OUTPUT != 0 {
                    self.t1_pb7 = !self.t1_pb7;
                    // read_port_b() reflects the updated t1_pb7.
                    let pb = self.read_port_b();
                    self.send_to_all(ViaProtocolMessage::PortState {
                        port: b'B',
                        port_state: pb,
                    });
                }
                if self.acr & T1_MODE_FREE_RUN != 0 {
                    // Reload from latch; account for any cycles past zero.
                    self.t1_counter = self.t1_latch;
                } else {
                    self.t1_running = false;
                    self.t1_counter = 0xFFFF;
                }
            } else {
                self.t1_counter = new_counter;
            }
        }
    }

    // NOTE: Same cycles == 1 constraint as tick_timer_1; see comment there.
    fn tick_timer_2(&mut self, cycles: u32) {
        if self.t2_running && self.acr & ACR_T2_PB6_COUNT == 0 {
            let (new_counter, wrapped) = self.t2_counter.overflowing_sub(cycles as u16);
            if wrapped || new_counter == 0 {
                if matches!(
                    self.sr_mode(),
                    SR_MODE_IN_T2 | SR_MODE_OUT_T2 | SR_MODE_OUT_FREE_T2
                ) {
                    self.sr_update(true);
                } else {
                    if self.t2_irq_armed {
                        self.set_ifr(IRQ_T2);
                        self.t2_irq_armed = false;
                    }
                    self.t2_counter = new_counter; // wraps naturally to 0xFFFF; counter keeps running
                }
            } else {
                self.t2_counter = new_counter;
            }
        } else if self.sr_t2_restart {
            self.sr_t2_restart = false;
            self.sr_start();
        }
    }

    fn tick_timers(&mut self, cycles: u32) {
        self.tick_timer_1(cycles);
        self.tick_timer_2(cycles);
    }
}

impl IoDevice for Via6522 {
    fn read(&mut self, address: u16) -> u8 {
        match address - self.address {
            0x0 => {
                // Reading ORB clears CB1 flag and CB2 flag (only in non-independent input modes).
                self.clear_ifr(IRQ_CB1);
                let cb2_mode = (self.pcr & PCR_CB2_MASK) >> 5;
                if cb2_mode != 1 && cb2_mode != 3 {
                    self.clear_ifr(IRQ_CB2);
                }
                self.read_port_b()
            }
            0x1 => {
                // Reading ORA clears CA1 flag and CA2 flag (only in non-independent input modes).
                self.clear_ifr(IRQ_CA1);
                let ca2_mode = (self.pcr & PCR_CA2_MASK) >> 1;
                if ca2_mode != 1 && ca2_mode != 3 {
                    self.clear_ifr(IRQ_CA2);
                }
                self.assert_ca2_handshake_or_pulse();
                self.read_port_a()
            }
            0x2 => self.ddrb,
            0x3 => self.ddra,
            0x4 => {
                // Reading T1CL clears T1 interrupt flag.
                self.clear_ifr(IRQ_T1);
                (self.t1_counter & 0xFF) as u8
            }
            0x5 => (self.t1_counter >> 8) as u8,
            0x6 => (self.t1_latch & 0xFF) as u8,
            0x7 => (self.t1_latch >> 8) as u8,
            0x8 => {
                // Reading T2CL clears T2 interrupt flag.
                self.clear_ifr(IRQ_T2);
                (self.t2_counter & 0xFF) as u8
            }
            0x9 => (self.t2_counter >> 8) as u8,
            0xA => {
                self.sr_start();
                self.sr
            }
            0xB => self.acr,
            0xC => self.pcr,
            0xD => self.ifr_read(),
            0xE => self.ier | 0x80, // bit 7 always reads as 1
            0xF => {
                // ORA no-handshake: read without clearing CA1/CA2 flags.
                self.read_port_a()
            }
            _ => 0,
        }
    }

    fn write(&mut self, address: u16, value: u8) {
        match address - self.address {
            0x0 => {
                // Writing ORB: update output register, clear CB1/CB2 flags (CB2 only in non-independent modes).
                let old_orb = self.orb;
                self.orb = value;
                self.clear_ifr(IRQ_CB1);
                let cb2_mode = (self.pcr & PCR_CB2_MASK) >> 5;
                if cb2_mode != 1 && cb2_mode != 3 {
                    self.clear_ifr(IRQ_CB2);
                }
                // Send port B state if any output pins changed.
                let old_b = (old_orb & self.ddrb) | (self.input_b & !self.ddrb);
                let new_b = self.read_port_b();
                if old_b != new_b {
                    self.send_to_all(ViaProtocolMessage::PortState {
                        port: b'B',
                        port_state: new_b,
                    });
                }
                self.assert_cb2_handshake_or_pulse();
            }
            0x1 => {
                // Writing ORA: update output register, clear CA1/CA2 flags (CA2 only in non-independent modes).
                let old_ora = self.ora;
                self.ora = value;
                self.clear_ifr(IRQ_CA1);
                let ca2_mode = (self.pcr & PCR_CA2_MASK) >> 1;
                if ca2_mode != 1 && ca2_mode != 3 {
                    self.clear_ifr(IRQ_CA2);
                }
                let old_a = (old_ora & self.ddra) | (self.input_a & !self.ddra);
                let new_a = self.read_port_a();
                if old_a != new_a {
                    self.send_to_all(ViaProtocolMessage::PortState {
                        port: b'A',
                        port_state: new_a,
                    });
                }
                self.assert_ca2_handshake_or_pulse();
            }
            0x2 => {
                let old_ddrb = self.ddrb;
                self.ddrb = value;
                // DDR change may change the effective output; send update.
                let old_b = (self.orb & old_ddrb) | (self.input_b & !old_ddrb);
                let new_b = self.read_port_b();
                if old_b != new_b {
                    self.send_to_all(ViaProtocolMessage::PortState {
                        port: b'B',
                        port_state: new_b,
                    });
                }
            }
            0x3 => {
                let old_ddra = self.ddra;
                self.ddra = value;
                let old_a = (self.ora & old_ddra) | (self.input_a & !old_ddra);
                let new_a = self.read_port_a();
                if old_a != new_a {
                    self.send_to_all(ViaProtocolMessage::PortState {
                        port: b'A',
                        port_state: new_a,
                    });
                }
            }
            0x4 => {
                // Write T1 latch low — just stores; does not start timer.
                self.t1_latch = (self.t1_latch & 0xFF00) | value as u16;
            }
            0x5 => {
                // Write T1 counter high — loads latch high, transfers latch to counter, starts timer.
                self.t1_latch = (self.t1_latch & 0x00FF) | ((value as u16) << 8);
                self.t1_counter = self.t1_latch;
                self.t1_running = true;
                self.clear_ifr(IRQ_T1);
                // Drive PB7 low when timer starts (per datasheet).
                if self.acr & ACR_T1_PB7_OUTPUT != 0 {
                    // Get current PB7 state without considering DDRB
                    let prev_pb7 = self.orb & 0x80 != 0;
                    // Drive PB7 low
                    let prev_t1_pb7 = self.t1_pb7;
                    self.t1_pb7 = false;
                    // Send a message only if PB7 was previously high or Timer 1 was holding PB7 high
                    if prev_pb7 || prev_t1_pb7 {
                        let pb = self.read_port_b();
                        self.send_to_all(ViaProtocolMessage::PortState {
                            port: b'B',
                            port_state: pb,
                        });
                    }
                }
            }
            0x6 => {
                self.t1_latch = (self.t1_latch & 0xFF00) | value as u16;
            }
            0x7 => {
                self.t1_latch = (self.t1_latch & 0x00FF) | ((value as u16) << 8);
                self.clear_ifr(IRQ_T1);
            }
            0x8 => {
                // Write T2 latch low.
                self.t2_latch_lo = value;
            }
            0x9 => {
                // Write T2 counter high — loads counter and latch, starts timer.
                self.t2_latch_hi = value;
                self.t2_counter = ((value as u16) << 8) | self.t2_latch_lo as u16;
                self.t2_running = true;
                self.t2_irq_armed = true;
                self.clear_ifr(IRQ_T2);
            }
            0xA => {
                self.sr = value;
                self.sr_start();
            }
            0xB => {
                // NOTE: Changing SR mode bits or timer-control bits while a shift register
                // operation or timer is actively running produces undefined behavior. The
                // datasheet does not specify mid-operation ACR writes, and this implementation
                // makes no attempt to handle them (a running SR continues with its existing
                // sr_count/sr_shifting_out/sr_external state). Real software should stop any
                // active operation before reconfiguring the ACR.
                let prev_acr = self.acr;
                self.acr = value;
                // If PB7 output mode is disabled while Timer 1 is holding PB7 high, and if
                // PB7 is configured as an output and is being driven low, we must signal
                // PB7's transition to the low state.
                let pb7_output_disabled =
                    (prev_acr & ACR_T1_PB7_OUTPUT) != 0 && (self.acr & ACR_T1_PB7_OUTPUT) == 0;
                let pb7_output_low = (self.ddrb & 0x80) != 0 && (self.orb & 0x80) == 0;
                if pb7_output_disabled && self.t1_pb7 && pb7_output_low {
                    self.send_to_all(ViaProtocolMessage::PortState {
                        port: b'B',
                        port_state: self.orb,
                    });
                }
            }
            0xC => {
                self.pcr = value;
                // Manual output modes take effect immediately when PCR is written.
                let ca2_mode = (self.pcr & PCR_CA2_MASK) >> 1;
                match ca2_mode {
                    6 if self.ca2 => {
                        // manual low
                        self.ca2 = false;
                        self.send_to_all(ViaProtocolMessage::ResetCtrl {
                            port: b'A',
                            reset_c1: false,
                            reset_c2: true,
                        });
                    }
                    7 if !self.ca2 => {
                        // manual high
                        self.ca2 = true;
                        self.send_to_all(ViaProtocolMessage::SetCtrl {
                            port: b'A',
                            set_c1: false,
                            set_c2: true,
                        });
                    }
                    _ => {}
                }
                let cb2_mode = (self.pcr & PCR_CB2_MASK) >> 5;
                match cb2_mode {
                    6 if self.cb2 => {
                        // manual low
                        self.cb2 = false;
                        self.send_to_all(ViaProtocolMessage::ResetCtrl {
                            port: b'B',
                            reset_c1: false,
                            reset_c2: true,
                        });
                    }
                    7 if !self.cb2 => {
                        // manual high
                        self.cb2 = true;
                        self.send_to_all(ViaProtocolMessage::SetCtrl {
                            port: b'B',
                            set_c1: false,
                            set_c2: true,
                        });
                    }
                    _ => {}
                }
            }
            0xD => {
                // Writing IFR clears the specified bits.
                self.clear_ifr(value);
            }
            0xE => {
                // Bit 7 selects set (1) or clear (0) mode for bits 0–6.
                if value & 0x80 != 0 {
                    self.ier |= value & 0x7F;
                } else {
                    self.ier &= !(value & 0x7F);
                }
            }
            0xF => {
                // ORA no-handshake write.
                let old_ora = self.ora;
                self.ora = value;
                let old_a = (old_ora & self.ddra) | (self.input_a & !self.ddra);
                let new_a = self.read_port_a();
                if old_a != new_a {
                    self.send_to_all(ViaProtocolMessage::PortState {
                        port: b'A',
                        port_state: new_a,
                    });
                }
            }
            _ => {}
        }
    }

    fn peek(&self, address: u16) -> u8 {
        match address - self.address {
            0x0 => self.read_port_b(),
            0x1 => self.read_port_a(),
            0x2 => self.ddrb,
            0x3 => self.ddra,
            0x4 => (self.t1_counter & 0xFF) as u8,
            0x5 => (self.t1_counter >> 8) as u8,
            0x6 => (self.t1_latch & 0xFF) as u8,
            0x7 => (self.t1_latch >> 8) as u8,
            0x8 => (self.t2_counter & 0xFF) as u8,
            0x9 => (self.t2_counter >> 8) as u8,
            0xA => self.sr,
            0xB => self.acr,
            0xC => self.pcr,
            0xD => self.ifr_read(),
            0xE => self.ier | 0x80,
            0xF => self.read_port_a(),
            _ => 0,
        }
    }

    fn tick(&mut self, cycles: u32) {
        self.check_peer_connected();
        self.poll_transports();
        for i in 0..2 * cycles {
            if self.sr_count > 0 && matches!(self.sr_mode(), SR_MODE_IN_PHI2 | SR_MODE_OUT_PHI2) {
                self.sr_update(i & 1 != 0);
                std::thread::sleep(Duration::from_micros(500));
            }
            self.poll_transports();
            if i & 1 == 0 {
                self.tick_timers(1);
            }
        }
        if self.shift.is_some() {
            self.tick_shift(cycles);
        }
    }

    fn reset(&mut self) {
        let address = self.address;
        let protocol = self.protocol;
        // A pending shift is dropped; its reply, if still due, is discarded when it comes.
        if self.shift.take().is_some_and(|shift| shift.reply.is_none())
            && let Some(peer) = self.exclusive_peer()
        {
            peer.replies_to_discard += 1;
        }
        let peer = std::mem::replace(&mut self.peer, Peer::None);
        let error_sender = self.error_sender.take();
        let reply_timeout = self.reply_timeout;
        // state that must be preserved because it is under peripheral control
        let input_b = self.input_b;
        let input_a = self.input_a;
        let ca1 = self.ca1;
        let ca2 = self.ca2;
        let cb1 = self.cb1;
        let cb2 = self.cb2;
        // state that should be preserved for consistency with real hardware
        let t1_latch = self.t1_latch;
        let t1_counter = self.t1_counter;
        let t2_latch_lo = self.t2_latch_lo;
        let t2_latch_hi = self.t2_latch_hi;
        let t2_counter = self.t2_counter;
        let sr = self.sr;
        let log_sender = self.log_sender.clone();
        *self = Self::new(self.name);
        self.address = address;
        self.protocol = protocol;
        self.peer = peer;
        self.error_sender = error_sender;
        self.reply_timeout = reply_timeout;
        self.log_sender = log_sender;
        // restore state under peripheral control
        self.input_b = input_b;
        self.input_a = input_a;
        self.ca1 = ca1;
        self.ca2 = ca2;
        self.cb1 = cb1;
        self.cb2 = cb2;
        // restore state that should be unaffected by reset
        self.t1_latch = t1_latch;
        self.t1_counter = t1_counter;
        self.t2_latch_lo = t2_latch_lo;
        self.t2_latch_hi = t2_latch_hi;
        self.t2_counter = t2_counter;
        self.sr = sr;
        log_msg!(
            self.log_sender,
            LogLevel::Info,
            LogCategory::Device,
            "{} reset",
            self.identity()
        );
        let current_state = self.current_state();
        self.send_state_to_all(current_state);
    }

    fn irq_active(&self) -> bool {
        self.ifr & self.ier & 0x7F != 0
    }

    fn name(&self) -> &str {
        self.name
    }

    fn identity_address(&self) -> u16 {
        self.address
    }

    fn shutdown(&mut self) {
        match &mut self.peer {
            Peer::None => {}
            Peer::Multipoint(pm) => pm.shutdown(),
            Peer::Exclusive(peer) => {
                peer.in_session = false;
                peer.transport.shutdown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::InternalPipeTransport;
    use crossbeam_channel::{Sender, unbounded};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const DEVICE_NAME: &str = "via6522";
    /// Client tag used for every simulated peripheral connection in these
    /// tests — a single peripheral, so any fixed value works.
    const TAG: u8 = 1;

    fn device() -> Via6522 {
        Via6522::new(DEVICE_NAME)
    }

    /// The multipoint protocol manager of a VIA attached with `attach_transport`.
    fn manager(via: &Via6522) -> &ProtocolManager<ViaProtocolMessage> {
        match &via.peer {
            Peer::Multipoint(pm) => pm,
            _ => panic!("no multipoint peer attached"),
        }
    }

    #[test]
    fn reset_logs_device_message() {
        let (sender, rx) = crate::logging::log_channel(4);
        let mut device = device().with_address(0xC000);
        device.set_log_sender(sender);
        device.reset();
        let received = rx.recv().unwrap();
        assert_eq!(received.category, LogCategory::Device);
        assert_eq!(received.message, format!("{DEVICE_NAME}@0xc000 reset"));
    }

    /// Blocks until `condition` returns `true`, polling with a yield loop
    /// rather than sleeping a guessed duration. Bounded so a genuinely stuck
    /// condition fails the test fast instead of hanging the suite.
    fn wait_until(mut condition: impl FnMut() -> bool, message: &str) {
        let deadline = Instant::now() + Duration::from_secs(1);
        while !condition() {
            assert!(Instant::now() < deadline, "{message}");
            std::thread::yield_now();
        }
    }

    /// Blocks until `tx`'s background relay thread has pulled every event
    /// sent so far off `tx`'s channel. `Sender::len() == 0` is a real
    /// completion signal from the channel itself, but only a partial one:
    /// the relay thread can be preempted between draining the channel and
    /// finishing the corresponding push into the device's relay ring, so
    /// this alone isn't sufficient synchronization before ticking — see
    /// [`wait_for_relay`].
    fn wait_for_channel_drain(tx: &Sender<TransportEvent>) {
        wait_until(
            || tx.is_empty(),
            "relay thread did not drain the send channel in time",
        );
    }

    /// Blocks until `via`'s relay has buffered at least `expected_total`
    /// events (the ring's own count, via `ProtocolManager::pending_len`), on
    /// top of confirming `tx`'s channel is drained. The channel alone isn't
    /// enough — the relay thread can be preempted between draining it and
    /// completing the ring push, a gap that widens under a loaded/parallel
    /// test run and was still enough to flake
    /// `sr_in_t2_data_captured_via_transport` with a channel-only check.
    /// [`send_byte`]/[`send_bytes`] compute `expected_total` from a baseline
    /// captured before sending, since the ring may already hold undrained
    /// events (e.g. the initial `Connected` message) by the time they're
    /// called. Replaces a fixed sleep-based guess that made these tests
    /// flaky under CI load (issue #321).
    fn wait_for_relay(via: &Via6522, tx: &Sender<TransportEvent>, expected_total: usize) {
        wait_for_channel_drain(tx);
        wait_until(
            || manager(via).pending_len() >= expected_total,
            "relay did not buffer the expected event(s) in time",
        );
    }

    /// Sends a single `Data(TAG, byte)` event and blocks until `via`'s relay
    /// has actually buffered it.
    fn send_byte(via: &Via6522, tx: &Sender<TransportEvent>, byte: u8) {
        let baseline = manager(via).pending_len();
        tx.send(TransportEvent::Data(TAG, byte)).unwrap();
        wait_for_relay(via, tx, baseline + 1);
    }

    /// `remote` is the device's outbound-write sink (verified via
    /// `collect_bytes`); `tx` feeds the device's inbound tagged relay
    /// directly, simulating a single already-connected peripheral (`Sender::send`
    /// a `Connected(TAG)` event up front, matching what a real multipoint
    /// transport does on accept). `pair_direct()` gives both ends of the
    /// test pipe no relay of their own, so this hand-fed tagged relay
    /// stands in for it.
    fn device_with_pipe() -> (Via6522, InternalPipeTransport, Sender<TransportEvent>) {
        let (local, remote) = InternalPipeTransport::pair_direct().unwrap();
        let (tx, rx) = unbounded();
        tx.send(TransportEvent::Connected(TAG)).unwrap();
        let relay = ChannelRelay::spawn(rx, 256);
        wait_for_channel_drain(&tx);
        wait_until(
            || !relay.is_empty(),
            "relay did not buffer the Connected event in time",
        );
        let mut via = Via6522::new(DEVICE_NAME);
        via.attach_transport(Box::new(local), relay);
        (via, remote, tx)
    }

    /// Feeds `s`'s bytes into the device's inbound relay as `Data(TAG, _)`
    /// events, simulating a peripheral protocol message arriving from the
    /// already-connected peer established by `device_with_pipe`, and blocks
    /// until `via`'s relay has actually buffered all of them.
    fn send_bytes(via: &Via6522, tx: &Sender<TransportEvent>, s: &str) {
        let baseline = manager(via).pending_len();
        for &b in s.as_bytes() {
            tx.send(TransportEvent::Data(TAG, b)).unwrap();
        }
        wait_for_relay(via, tx, baseline + s.len());
    }

    fn collect_bytes(remote: &mut InternalPipeTransport) -> Vec<u8> {
        let mut buf = Vec::new();
        while let Some(b) = remote.try_recv() {
            buf.push(b);
        }
        buf
    }

    // --- Initial state ---

    #[test]
    fn new_all_registers_zero() {
        let via = device();
        assert_eq!(via.peek(0x0), 0); // ORB
        assert_eq!(via.peek(0x1), 0); // ORA
        assert_eq!(via.peek(0x2), 0); // DDRB
        assert_eq!(via.peek(0x3), 0); // DDRA
        assert_eq!(via.peek(0xB), 0); // ACR
        assert_eq!(via.peek(0xC), 0); // PCR
    }

    #[test]
    fn new_ier_reads_with_bit7_set() {
        let via = device();
        assert_eq!(via.peek(0xE), 0x80);
    }

    #[test]
    fn new_irq_not_active() {
        let via = device();
        assert!(!via.irq_active());
    }

    // --- DDR and port read/write ---

    #[test]
    fn ddrb_controls_output_vs_input() {
        let mut via = device();
        via.write(0x2, 0xF0); // upper nibble = output, lower = input
        via.input_b = 0x0A; // simulate peripheral driving lower nibble
        via.write(0x0, 0x50); // write 0x50 to ORB (upper nibble)
        assert_eq!(via.read(0x0), 0x5A); // output bits from ORB, input bits from input_b
    }

    #[test]
    fn ddra_controls_output_vs_input() {
        let mut via = device();
        via.write(0x3, 0x0F); // lower nibble = output, upper = input
        via.input_a = 0xC0;
        via.write(0x1, 0x07);
        assert_eq!(via.read(0x1), 0xC7);
    }

    #[test]
    fn write_read_ddrb() {
        let mut via = device();
        via.write(0x2, 0xAA);
        assert_eq!(via.peek(0x2), 0xAA);
    }

    #[test]
    fn write_read_ddra() {
        let mut via = device();
        via.write(0x3, 0x55);
        assert_eq!(via.peek(0x3), 0x55);
    }

    // --- ACR / PCR ---

    #[test]
    fn write_read_acr() {
        let mut via = device();
        via.write(0xB, 0x5A);
        assert_eq!(via.peek(0xB), 0x5A);
    }

    #[test]
    fn write_read_pcr() {
        let mut via = device();
        via.write(0xC, 0xA5);
        assert_eq!(via.peek(0xC), 0xA5);
    }

    // --- IER ---

    #[test]
    fn ier_set_bits_with_bit7() {
        let mut via = device();
        via.write(0xE, 0x82); // set bit 1 (CA1)
        assert_eq!(via.peek(0xE), 0x82); // bit 7 always 1 on read
    }

    #[test]
    fn ier_clear_bits_without_bit7() {
        let mut via = device();
        via.write(0xE, 0xFF); // set all
        via.write(0xE, 0x02); // clear bit 1
        assert_eq!(via.peek(0xE), 0xFD);
    }

    // --- IFR ---

    #[test]
    fn write_ifr_clears_bits() {
        let mut via = device();
        via.set_ifr(0x42); // manually set bits 1 and 6
        via.write(0xD, 0x40); // clear bit 6
        assert_eq!(via.peek(0xD) & 0x7F, 0x02);
    }

    #[test]
    fn ifr_bit7_set_when_enabled_flag_set() {
        let mut via = device();
        via.write(0xE, 0x82); // enable CA1
        via.set_ifr(IRQ_CA1);
        assert_ne!(via.peek(0xD) & 0x80, 0);
    }

    #[test]
    fn ifr_bit7_clear_when_no_enabled_flags() {
        let mut via = device();
        via.set_ifr(IRQ_CA1); // flag set but IER has CA1 disabled
        assert_eq!(via.peek(0xD) & 0x80, 0);
    }

    #[test]
    fn irq_active_when_enabled_flag_set() {
        let mut via = device();
        via.write(0xE, 0x82); // enable CA1
        via.set_ifr(IRQ_CA1);
        assert!(via.irq_active());
    }

    #[test]
    fn irq_inactive_when_flag_not_enabled() {
        let mut via = device();
        via.set_ifr(IRQ_CA1); // flag set but not enabled in IER
        assert!(!via.irq_active());
    }

    // --- Read side effects ---

    #[test]
    fn read_orb_clears_cb1_cb2_flags() {
        let mut via = device();
        via.set_ifr(IRQ_CB1 | IRQ_CB2);
        via.read(0x0);
        assert_eq!(via.peek(0xD) & (IRQ_CB1 | IRQ_CB2), 0);
    }

    #[test]
    fn read_ora_clears_ca1_ca2_flags() {
        let mut via = device();
        via.set_ifr(IRQ_CA1 | IRQ_CA2);
        via.read(0x1);
        assert_eq!(via.peek(0xD) & (IRQ_CA1 | IRQ_CA2), 0);
    }

    #[test]
    fn read_t1cl_clears_t1_flag() {
        let mut via = device();
        via.set_ifr(IRQ_T1);
        via.read(0x4);
        assert_eq!(via.peek(0xD) & IRQ_T1, 0);
    }

    #[test]
    fn read_t2cl_clears_t2_flag() {
        let mut via = device();
        via.set_ifr(IRQ_T2);
        via.read(0x8);
        assert_eq!(via.peek(0xD) & IRQ_T2, 0);
    }

    #[test]
    fn read_sr_clears_sr_flag() {
        let mut via = device();
        via.set_ifr(IRQ_SR);
        via.read(0xA);
        assert_eq!(via.peek(0xD) & IRQ_SR, 0);
    }

    #[test]
    fn peek_does_not_clear_flags() {
        let mut via = device();
        via.set_ifr(IRQ_CA1 | IRQ_CB1 | IRQ_T1 | IRQ_T2);
        let _ = via.peek(0x0); // ORB
        let _ = via.peek(0x1); // ORA
        let _ = via.peek(0x4); // T1CL
        let _ = via.peek(0x8); // T2CL
        assert_eq!(via.peek(0xD) & 0x7F, IRQ_CA1 | IRQ_CB1 | IRQ_T1 | IRQ_T2);
    }

    // --- Timer 1 ---

    #[test]
    fn t1_write_ch_starts_timer() {
        let mut via = device();
        via.write(0x4, 0x10); // latch low
        via.write(0x5, 0x00); // latch high + start
        assert_eq!(via.peek(0x4), 0x10);
        assert!(via.t1_running);
    }

    #[test]
    fn t1_one_shot_fires_irq_on_underflow() {
        let mut via = device();
        via.write(0xE, 0xC0); // enable T1 IRQ
        via.write(0xB, T1_MODE_ONE_SHOT); // one-shot mode
        via.write(0x4, 10u8);
        via.write(0x5, 0x00);
        via.tick(10);
        assert_ne!(via.peek(0xD) & IRQ_T1, 0);
        assert!(via.irq_active());
    }

    #[test]
    fn t1_one_shot_stops_after_underflow() {
        let mut via = device();
        via.write(0x4, 5u8);
        via.write(0x5, 0x00);
        via.tick(10);
        assert!(!via.t1_running);
    }

    #[test]
    fn t1_free_run_reloads_after_underflow() {
        let mut via = device();
        via.write(0xB, T1_MODE_FREE_RUN);
        via.write(0x4, 10u8);
        via.write(0x5, 0x00);
        via.tick(10); // first underflow
        assert!(via.t1_running);
        assert_ne!(via.peek(0xD) & IRQ_T1, 0);
    }

    #[test]
    fn t1_write_latch_high_clears_t1_flag() {
        let mut via = device();
        via.set_ifr(IRQ_T1);
        via.write(0x7, 0x00); // write latch high
        assert_eq!(via.peek(0xD) & IRQ_T1, 0);
    }

    #[test]
    fn t1_one_shot_with_pb7_output_sends_pb7_low_at_start_when_needed() {
        let (mut via, mut remote, tx) = device_with_pipe();
        send_byte(&via, &tx, 0x20);
        via.tick(1); // process handshake

        via.orb = 0x80; // set PB7 high
        via.write(0xB, T1_MODE_ONE_SHOT | ACR_T1_PB7_OUTPUT);
        via.write(0x4, 10);
        via.write(0x5, 0);
        via.tick(5);

        let received = collect_bytes(&mut remote);
        assert!(
            received.windows(3).any(|w| w == b"B00"),
            "expected B00 in {:?}",
            String::from_utf8_lossy(&received)
        );

        via.tick(5);

        let received = collect_bytes(&mut remote);
        assert!(
            received.windows(3).any(|w| w == b"B80"),
            "expected B80 in {:?}",
            String::from_utf8_lossy(&received)
        );

        via.orb = 0x0; // set PB7 low
        via.t1_pb7 = false; // Timer 1 PB7 is driving PB7 low
        via.write(0xB, T1_MODE_ONE_SHOT | ACR_T1_PB7_OUTPUT);
        via.write(0x4, 10);
        via.write(0x5, 0);
        via.tick(10);

        let received = collect_bytes(&mut remote);
        assert!(
            !received.windows(3).any(|w| w == b"B00"),
            "didn't expect B00 in {:?}",
            String::from_utf8_lossy(&received)
        );
        assert!(
            received.windows(3).any(|w| w == b"B80"),
            "expected B80 in {:?}",
            String::from_utf8_lossy(&received)
        );
    }

    #[test]
    fn t1_pb7_output_mode_sends_pb7_low_if_needed_when_pb7_output_mode_disabled() {
        let (mut via, mut remote, tx) = device_with_pipe();
        send_byte(&via, &tx, 0x20);
        via.tick(1); // process handshake

        via.ddrb = 0x80; // PB7 is an output
        via.orb = 0x00; // set PB7 low
        via.write(0xB, T1_MODE_ONE_SHOT | ACR_T1_PB7_OUTPUT);
        via.write(0x4, 5);
        via.write(0x5, 0);
        via.tick(5);

        let received = collect_bytes(&mut remote);
        assert!(
            received.windows(3).any(|w| w == b"B80"),
            "expected B80 in {:?}",
            String::from_utf8_lossy(&received)
        );

        via.write(0xB, 0); // disable PB7 output mode

        let received = collect_bytes(&mut remote);
        assert!(
            received.windows(3).any(|w| w == b"B00"),
            "expected B00 in {:?}",
            String::from_utf8_lossy(&received)
        );
    }

    // --- Timer 2 ---

    #[test]
    fn t2_write_ch_starts_timer() {
        let mut via = device();
        via.write(0x8, 0x05); // latch low
        via.write(0x9, 0x00); // high + start
        assert!(via.t2_running);
    }

    #[test]
    fn t2_fires_irq_on_underflow() {
        let mut via = device();
        via.write(0xE, 0xA0); // enable T2 IRQ
        via.write(0x8, 5u8);
        via.write(0x9, 0x00);
        via.tick(5);
        assert_ne!(via.peek(0xD) & IRQ_T2, 0);
        assert!(via.irq_active());
    }

    #[test]
    fn t2_disarms_irq_after_underflow() {
        let mut via = device();
        via.write(0x8, 5u8);
        via.write(0x9, 0x00);
        via.tick(10);
        assert!(!via.t2_irq_armed, "IRQ arm must be cleared after underflow");
        assert!(via.t2_running, "counter must keep running after underflow");
    }

    #[test]
    fn t2_counter_continues_after_underflow() {
        let mut via = device();
        via.write(0x8, 5u8);
        via.write(0x9, 0x00);
        via.tick(5); // 5th tick_timers call: counter reaches 0 → underflow, counter = 0
        // Next tick immediately underflows again (0 - 1 wraps to 0xFFFF), then keeps decrementing.
        via.tick(3); // 3 more tick_timers calls: 0→0xFFFF, 0xFFFF→0xFFFE, 0xFFFE→0xFFFD
        assert!(
            via.t2_counter < 0xFFFF,
            "counter must keep decrementing after underflow, got 0x{:04X}",
            via.t2_counter
        );
    }

    #[test]
    fn t2_does_not_fire_irq_again_after_underflow_without_reload() {
        let mut via = device();
        via.write(0x8, 3u8);
        via.write(0x9, 0x00);
        via.tick(3); // underflow → IRQ fires
        via.write(0xD, IRQ_T2); // clear IRQ_T2
        // Tick enough for counter to wrap from 0xFFFF back to near 0 and underflow again.
        via.tick(0xFFFF);
        assert_eq!(
            via.peek(0xD) & IRQ_T2,
            0,
            "IRQ_T2 must not fire again without reloading T2CH"
        );
    }

    // --- Timer 1 additional coverage ---

    #[test]
    fn t1_latch_low_read_returns_latch_not_counter() {
        let mut via = device();
        via.write(0x4, 0x10u8); // latch low = 0x10
        via.write(0x5, 0x00); // start timer, period = 0x0010
        via.tick(8); // counter now 0x0008
        assert_eq!(
            via.read(0x6),
            0x10,
            "T1L-L read must return latch, not counter"
        );
    }

    #[test]
    fn t1_latch_low_read_does_not_clear_irq() {
        let mut via = device();
        via.set_ifr(IRQ_T1);
        via.read(0x6); // T1L-L read must not clear IRQ_T1
        assert_ne!(
            via.peek(0xD) & IRQ_T1,
            0,
            "IRQ_T1 must not be cleared by T1L-L read"
        );
    }

    #[test]
    fn t1_latch_high_write_does_not_reload_counter() {
        let mut via = device();
        via.write(0x4, 20u8);
        via.write(0x5, 0x00); // start, period = 20
        via.tick(8); // counter ≈ 12
        let counter_before = via.t1_counter;
        via.write(0x7, 0x00); // write T1L-H — clears IRQ but must not reload counter
        assert_eq!(
            via.t1_counter, counter_before,
            "T1L-H write must not reload the running counter"
        );
    }

    #[test]
    fn t1_retrigger_restarts_countdown_from_new_latch() {
        let mut via = device();
        via.write(0x4, 20u8);
        via.write(0x5, 0x00); // start, period = 20
        via.tick(5); // mid-countdown
        via.write(0x4, 0x0Au8); // new latch low = 10
        via.write(0x5, 0x00); // write T1CH — re-triggers with new period 10
        assert_eq!(
            via.t1_counter, 10,
            "re-trigger must load new latch value into counter"
        );
        assert!(via.t1_running);
        assert_eq!(
            via.peek(0xD) & IRQ_T1,
            0,
            "IRQ_T1 must be cleared on re-trigger"
        );
    }

    #[test]
    fn t1_free_run_fires_irq_on_consecutive_underflows() {
        let mut via = device();
        via.write(0xB, T1_MODE_FREE_RUN);
        via.write(0x4, 5u8);
        via.write(0x5, 0x00); // period = 5
        via.tick(5); // first underflow
        assert_ne!(
            via.peek(0xD) & IRQ_T1,
            0,
            "IRQ_T1 must be set after first underflow"
        );
        via.read(0x4); // clear IRQ_T1 by reading T1CL
        via.tick(5); // second underflow
        assert_ne!(
            via.peek(0xD) & IRQ_T1,
            0,
            "IRQ_T1 must fire again after second underflow"
        );
    }

    #[test]
    fn t1_latch_update_while_running_takes_effect_on_next_reload() {
        let mut via = device();
        via.write(0xB, T1_MODE_FREE_RUN);
        via.write(0x4, 20u8);
        via.write(0x5, 0x00); // period = 20, timer running
        // Update latch only while running (offsets 0x4 and 0x7 — no counter reload).
        via.write(0x4, 0x0Au8); // new latch low = 10
        via.write(0x7, 0x00); // new latch high = 0; IRQ cleared, counter not reloaded
        via.tick(20); // first underflow: reloads from new latch (10)
        via.read(0x4); // clear IRQ_T1
        via.tick(10); // second period of 10
        assert_ne!(
            via.peek(0xD) & IRQ_T1,
            0,
            "IRQ_T1 must fire with the new latch period after reload"
        );
    }

    // --- Timer 1 PB7 toggle ---

    #[test]
    fn t1_pb7_toggles_on_underflow_when_enabled() {
        let mut via = device();
        via.write(0xB, ACR_T1_PB7_OUTPUT | T1_MODE_FREE_RUN);
        via.write(0x4, 5);
        via.write(0x5, 0);
        let before = via.read_port_b() & 0x80;
        via.tick(5);
        let after = via.read_port_b() & 0x80;
        assert_ne!(before, after);
    }

    #[test]
    fn t1_pb7_overrides_orb7() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        via.tick(1); // process handshake

        let received = collect_bytes(&mut remote);
        // The state dump sends initial state; ORB write sends "B00".
        assert!(
            received.windows(3).any(|w| w == b"B00"),
            "expected B00 in {:?}",
            String::from_utf8_lossy(&received)
        );

        via.write(0xB, ACR_T1_PB7_OUTPUT | T1_MODE_FREE_RUN);
        via.write(0x4, 5);
        via.write(0x5, 0);

        via.tick(5);
        let received = collect_bytes(&mut remote);
        // When the timer reaches zero, port B output should be emitted with PB7 = 1
        assert!(
            received.windows(3).any(|w| w == b"B80"),
            "expected B80 in {:?}",
            String::from_utf8_lossy(&received)
        );

        via.tick(5);
        let received = collect_bytes(&mut remote);
        // When the timer reaches zero again, port B output should be emitted with PB7 = 0
        assert!(
            received.windows(3).any(|w| w == b"B00"),
            "expected B80 in {:?}",
            String::from_utf8_lossy(&received)
        );
    }

    // --- Port output sends protocol message ---

    #[test]
    fn write_orb_sends_port_b_state_change() {
        let (mut via, mut remote, tx) = device_with_pipe();
        send_byte(&via, &tx, 0x20);
        via.tick(1); // process handshake

        // Configure PB0 as output.
        via.write(0x2, 0x01);
        via.write(0x0, 0x01); // drive PB0 high

        let received = collect_bytes(&mut remote);
        // The state dump sends initial state; ORB write sends "B01".
        assert!(
            received.windows(3).any(|w| w == b"B01"),
            "expected B01 in {:?}",
            String::from_utf8_lossy(&received)
        );
    }

    // --- Incoming peripheral message must not echo raw input on VIA-driven pins (issue #609) ---

    #[test]
    fn incoming_set_port_a_does_not_echo_raw_value_for_output_pins() {
        let (mut via, mut remote, tx) = device_with_pipe();
        send_byte(&via, &tx, 0x20); // ASCII
        via.tick(1); // handshake
        via.write(0x3, 0xF0); // DDRA: PA7-PA4 are VIA outputs; ORA is never written (stays 0)
        collect_bytes(&mut remote); // drain the state dump and any DDRA-triggered change

        send_bytes(&via, &tx, "SA80"); // peripheral pulls PA7 (a VIA output pin) high
        via.tick(1);

        let received = collect_bytes(&mut remote);
        assert!(
            !received.windows(3).any(|w| w == b"A80"),
            "must not echo the peripheral's own raw pull as PortState on a VIA output pin: {:?}",
            String::from_utf8_lossy(&received)
        );
        // ORA was never written, so the DDR-composed level for PA7 stays 0 regardless of the
        // peripheral's pull.
        assert_eq!(via.read_port_a() & 0x80, 0);
    }

    #[test]
    fn incoming_set_port_b_does_not_echo_raw_value_for_output_pins() {
        let (mut via, mut remote, tx) = device_with_pipe();
        send_byte(&via, &tx, 0x20); // ASCII
        via.tick(1); // handshake
        via.write(0x2, 0xF0); // DDRB: PB7-PB4 are VIA outputs; ORB is never written (stays 0)
        collect_bytes(&mut remote); // drain the state dump and any DDRB-triggered change

        send_bytes(&via, &tx, "SB80"); // peripheral pulls PB7 (a VIA output pin) high
        via.tick(1);

        let received = collect_bytes(&mut remote);
        assert!(
            !received.windows(3).any(|w| w == b"B80"),
            "must not echo the peripheral's own raw pull as PortState on a VIA output pin: {:?}",
            String::from_utf8_lossy(&received)
        );
        assert_eq!(via.read_port_b() & 0x80, 0);
    }

    // --- Incoming port message updates input pins ---

    #[test]
    fn incoming_port_b_message_updates_input_b() {
        let (mut via, _remote, tx) = device_with_pipe();
        send_byte(&via, &tx, 0x20); // ASCII
        via.tick(1); // handshake

        send_bytes(&via, &tx, "BAB");
        via.tick(1);

        // PB pins configured as inputs (DDRB=0), so read returns input_b.
        assert_eq!(via.read(0x0), 0xAB);
    }

    #[test]
    fn incoming_port_a_message_updates_input_a() {
        let (mut via, _remote, tx) = device_with_pipe();
        send_byte(&via, &tx, 0x20); // ASCII
        via.tick(1); // handshake

        send_bytes(&via, &tx, "A55");
        via.tick(1);

        // PA pins configured as inputs (DDRA=0), so read returns input_a.
        assert_eq!(via.read(0x1), 0x55);
    }

    // --- Control signal interrupts ---

    #[test]
    fn incoming_ca1_low_triggers_irq_when_neg_edge_configured() {
        let (mut via, _remote, tx) = device_with_pipe();
        via.write(0xE, 0x82); // enable CA1 IRQ
        via.write(0xC, 0x00); // PCR: CA1 negative edge (bit 0 = 0)
        via.ca1 = true; // start high

        send_byte(&via, &tx, 0x20);
        via.tick(1); // handshake

        send_bytes(&via, &tx, "RCA1");
        via.tick(1);

        assert_ne!(via.peek(0xD) & IRQ_CA1, 0);
        assert!(via.irq_active());
    }

    #[test]
    fn incoming_ca1_high_does_not_trigger_when_neg_edge_configured() {
        let (mut via, _remote, tx) = device_with_pipe();
        via.write(0xE, 0x82); // enable CA1 IRQ
        via.write(0xC, 0x00); // PCR: CA1 negative edge
        via.ca1 = false;

        send_byte(&via, &tx, 0x20);
        via.tick(1);

        send_bytes(&via, &tx, "CA11");
        via.tick(1);

        assert_eq!(via.peek(0xD) & IRQ_CA1, 0);
    }

    #[test]
    fn incoming_ca2_triggers_irq_when_input_mode() {
        let (mut via, _remote, tx) = device_with_pipe();
        via.write(0xE, 0x81); // enable CA2 IRQ
        via.write(0xC, 0x00); // PCR bits 3:1 = 000 → CA2 input, negative edge
        via.ca2 = true;

        send_byte(&via, &tx, 0x20);
        via.tick(1);

        send_bytes(&via, &tx, "RCA2");
        via.tick(1);

        assert_ne!(via.peek(0xD) & IRQ_CA2, 0);
    }

    #[test]
    fn incoming_cb1_triggers_irq_when_neg_edge_configured() {
        let (mut via, _remote, tx) = device_with_pipe();
        via.write(0xE, 0x90); // enable CB1 IRQ
        via.write(0xC, 0x00); // PCR: CB1 negative edge (bit 4 = 0)
        via.cb1 = true;

        send_byte(&via, &tx, 0x20);
        via.tick(1);

        send_bytes(&via, &tx, "RCB1");
        via.tick(1);

        assert_ne!(via.peek(0xD) & IRQ_CB1, 0);
        assert!(via.irq_active());
    }

    #[test]
    fn incoming_cb2_triggers_irq_when_input_mode() {
        let (mut via, _remote, tx) = device_with_pipe();
        via.write(0xE, 0x88); // enable CB2 IRQ
        via.write(0xC, 0x00); // PCR bits 7:5 = 000 → CB2 input, negative edge
        via.cb2 = true;

        send_byte(&via, &tx, 0x20);
        via.tick(1);

        send_bytes(&via, &tx, "RCB2");
        via.tick(1);

        assert_ne!(via.peek(0xD) & IRQ_CB2, 0);
    }

    // --- peek does not affect timer counters or flags ---

    #[test]
    fn peek_t1_does_not_clear_flag_or_alter_counter() {
        let mut via = device();
        via.write(0x4, 10u8);
        via.write(0x5, 0x00);
        via.tick(10); // underflow: sets IRQ_T1, stops timer
        let counter_after = via.t1_counter;
        let _ = via.peek(0x4); // must not clear T1 flag or alter counter
        assert_eq!(via.t1_counter, counter_after);
        assert_ne!(via.peek(0xD) & IRQ_T1, 0);
    }

    #[test]
    fn peek_t2_does_not_affect_counter() {
        let mut via = device();
        via.write(0x8, 100u8);
        via.write(0x9, 0x00);
        via.tick(10);
        let after_tick = via.t2_counter;
        let _ = via.peek(0x8);
        assert_eq!(via.t2_counter, after_tick);
    }

    // --- State dump on handshake ---

    #[test]
    fn state_dump_sends_expected_messages() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        via.ca1 = true;
        via.cb2 = true;

        via.tick(3);

        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);

        assert!(s.contains("A00"), "expected A00 in state dump, got: {s}");
        assert!(s.contains("B00"), "expected B00 in state dump, got: {s}");
        assert!(s.contains("CA10"), "expected CA10 in state dump, got: {s}");
        assert!(s.contains("CB01"), "expected CB01 in state dump, got: {s}");
    }

    // --- Interrupts for CA1, CA2, CB1, CB2  ---

    const PCR_CB1_INPUT_NEGATIVE_EDGE: u8 = 0;
    const PCR_CB1_INPUT_POSITIVE_EDGE: u8 = PCR_CB1_EDGE;
    const PCR_CA1_INPUT_NEGATIVE_EDGE: u8 = 0;
    const PCR_CA1_INPUT_POSITIVE_EDGE: u8 = PCR_CA1_EDGE;

    const PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE: u8 = 0b00100000;
    const PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_POSITIVE_EDGE: u8 = 0b01100000;
    const PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE: u8 = 0b00000010;
    const PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_POSITIVE_EDGE: u8 = 0b00000110;

    // CA2 bits 3:1 / CB2 bits 7:5: non-independent input modes and output mode
    const PCR_CA2_INPUT_NEGATIVE_EDGE: u8 = 0b00000000; // bits 3:1 = 000
    const PCR_CA2_INPUT_POSITIVE_EDGE: u8 = 0b00000100; // bits 3:1 = 010
    const PCR_CA2_OUTPUT_LOW: u8 = 0b00001100; // bits 3:1 = 110
    const PCR_CB2_INPUT_NEGATIVE_EDGE: u8 = 0b00000000; // bits 7:5 = 000
    const PCR_CB2_INPUT_POSITIVE_EDGE: u8 = 0b01000000; // bits 7:5 = 010
    const PCR_CB2_OUTPUT_LOW: u8 = 0b11000000; // bits 7:5 = 110

    #[test]
    fn ca1_negative_edge_triggers_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca1 = true;
        via.write(0xc, PCR_CA1_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'A',
            reset_c1: true,
            reset_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CA1, 0);
    }

    #[test]
    fn ca1_negative_edge_does_not_trigger_irq_when_level_low() {
        let (mut via, _, _tx) = device_with_pipe();
        via.ca1 = false;
        via.write(0xc, PCR_CA1_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'A',
            reset_c1: true,
            reset_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CA1, 0);
    }

    #[test]
    fn ca1_positive_edge_triggers_irq_when_level_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca1 = false;
        via.write(0xc, PCR_CA1_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'A',
            set_c1: true,
            set_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CA1, 0);
    }

    #[test]
    fn ca1_positive_edge_does_not_trigger_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca1 = true;
        via.write(0xc, PCR_CA1_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'A',
            set_c1: true,
            set_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CA1, 0);
    }

    #[test]
    fn cb1_negative_edge_triggers_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb1 = true;
        via.write(0xc, PCR_CB1_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'B',
            reset_c1: true,
            reset_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CB1, 0);
    }

    #[test]
    fn cb1_negative_edge_does_not_trigger_irq_when_level_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb1 = false;
        via.write(0xc, PCR_CB1_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'B',
            reset_c1: true,
            reset_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CB1, 0);
    }

    #[test]
    fn cb1_positive_edge_triggers_irq_when_level_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb1 = false;
        via.write(0xc, PCR_CB1_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'B',
            set_c1: true,
            set_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CB1, 0);
    }

    #[test]
    fn cb1_positive_edge_does_not_trigger_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb1 = true;
        via.write(0xc, PCR_CB1_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'B',
            set_c1: true,
            set_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CB1, 0);
    }

    #[test]
    fn ca2_negative_edge_triggers_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xc, PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'A',
            reset_c1: false,
            reset_c2: true,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CA2, 0);
    }

    #[test]
    fn ca2_negative_edge_does_not_trigger_irq_when_level_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = false;
        via.write(0xc, PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'A',
            reset_c1: false,
            reset_c2: true,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CA2, 0);
    }

    #[test]
    fn ca2_positive_edge_triggers_irq_when_level_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = false;
        via.write(0xc, PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'A',
            set_c1: false,
            set_c2: true,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CA2, 0);
    }

    #[test]
    fn ca2_positive_edge_does_not_trigger_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xc, PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'A',
            set_c1: false,
            set_c2: true,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CA2, 0);
    }

    #[test]
    fn cb2_negative_edge_triggers_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.write(0xc, PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'B',
            reset_c1: false,
            reset_c2: true,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CB2, 0);
    }

    #[test]
    fn cb2_negative_edge_does_not_trigger_irq_when_level_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = false;
        via.write(0xc, PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'B',
            reset_c1: true,
            reset_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CB2, 0);
    }

    #[test]
    fn cb2_positive_edge_triggers_irq_when_level_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = false;
        via.write(0xc, PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'B',
            set_c1: false,
            set_c2: true,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_ne!(int_flags & IRQ_CB2, 0);
    }

    #[test]
    fn cb2_positive_edge_does_not_trigger_irq_when_level_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.write(0xc, PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_POSITIVE_EDGE);
        via.apply_message(ViaProtocolMessage::SetCtrl {
            port: b'B',
            set_c1: true,
            set_c2: false,
        });
        via.tick(2);
        let int_flags = via.read(0xd);
        assert_eq!(int_flags & IRQ_CB2, 0);
    }

    #[test]
    fn ca2_non_independent_negative_edge_triggers_irq_when_level_high() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xC, PCR_CA2_INPUT_NEGATIVE_EDGE);
        send_bytes(&via, &tx, "RCA2");
        via.tick(1);
        assert_ne!(via.peek(0xD) & IRQ_CA2, 0);
    }

    #[test]
    fn ca2_non_independent_positive_edge_triggers_irq_when_level_low() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = false;
        via.write(0xC, PCR_CA2_INPUT_POSITIVE_EDGE);
        send_bytes(&via, &tx, "SCA2");
        via.tick(1);
        assert_ne!(via.peek(0xD) & IRQ_CA2, 0);
    }

    #[test]
    fn ca2_output_mode_does_not_trigger_irq() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xC, PCR_CA2_OUTPUT_LOW);
        send_bytes(&via, &tx, "RCA2");
        via.tick(1);
        assert_eq!(via.peek(0xD) & IRQ_CA2, 0);
    }

    #[test]
    fn ca2_output_mode_does_not_update_ca2_state() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        // Write PCR first (ca2 is false by default, so no immediate transition).
        via.write(0xC, PCR_CA2_OUTPUT_LOW);
        // A peripheral message asserting CA2 high must not overwrite the driven-low state.
        send_bytes(&via, &tx, "SCA2");
        via.tick(1);
        assert!(
            !via.ca2,
            "ca2 must not be overwritten by peripheral message in output mode"
        );
    }

    #[test]
    fn cb2_non_independent_negative_edge_triggers_irq_when_level_high() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.write(0xC, PCR_CB2_INPUT_NEGATIVE_EDGE);
        send_bytes(&via, &tx, "RCB2");
        via.tick(1);
        assert_ne!(via.peek(0xD) & IRQ_CB2, 0);
    }

    #[test]
    fn cb2_non_independent_positive_edge_triggers_irq_when_level_low() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = false;
        via.write(0xC, PCR_CB2_INPUT_POSITIVE_EDGE);
        send_bytes(&via, &tx, "SCB2");
        via.tick(1);
        assert_ne!(via.peek(0xD) & IRQ_CB2, 0);
    }

    #[test]
    fn cb2_output_mode_does_not_trigger_irq() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.write(0xC, PCR_CB2_OUTPUT_LOW);
        send_bytes(&via, &tx, "RCB2");
        via.tick(1);
        assert_eq!(via.peek(0xD) & IRQ_CB2, 0);
    }

    #[test]
    fn cb2_output_mode_does_not_update_cb2_state() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        // Write PCR first (cb2 is false by default, so no immediate transition).
        via.write(0xC, PCR_CB2_OUTPUT_LOW);
        // A peripheral message asserting CB2 high must not overwrite the driven-low state.
        send_bytes(&via, &tx, "SCB2");
        via.tick(1);
        assert!(
            !via.cb2,
            "cb2 must not be overwritten by peripheral message in output mode"
        );
    }

    // --- Handshake/pulse output modes ---

    const PCR_CA2_HANDSHAKE_OUTPUT: u8 = 0b00001000; // bits 3:1 = 100
    const PCR_CA2_PULSE_OUTPUT: u8 = 0b00001010; // bits 3:1 = 101
    const PCR_CA2_MANUAL_HIGH_OUTPUT: u8 = 0b00001110; // bits 3:1 = 111
    const PCR_CB2_HANDSHAKE_OUTPUT: u8 = 0b10000000; // bits 7:5 = 100
    const PCR_CB2_PULSE_OUTPUT: u8 = 0b10100000; // bits 7:5 = 101
    const PCR_CB2_MANUAL_HIGH_OUTPUT: u8 = 0b11100000; // bits 7:5 = 111

    // --- IFR clearing with independent input modes ---

    #[test]
    fn ca2_independent_input_ifr_not_cleared_by_ora_read() {
        let mut via = device();
        via.set_ifr(IRQ_CA2);
        via.write(0xC, PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.read(0x1);
        assert_ne!(
            via.peek(0xD) & IRQ_CA2,
            0,
            "IRQ_CA2 must not be cleared by ORA read in independent mode"
        );
    }

    #[test]
    fn ca2_independent_input_ifr_not_cleared_by_ora_write() {
        let mut via = device();
        via.set_ifr(IRQ_CA2);
        via.write(0xC, PCR_CA2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.write(0x1, 0x00);
        assert_ne!(
            via.peek(0xD) & IRQ_CA2,
            0,
            "IRQ_CA2 must not be cleared by ORA write in independent mode"
        );
    }

    #[test]
    fn ca2_non_independent_input_ifr_cleared_by_ora_read() {
        let mut via = device();
        via.set_ifr(IRQ_CA2);
        via.write(0xC, PCR_CA2_INPUT_NEGATIVE_EDGE);
        via.read(0x1);
        assert_eq!(
            via.peek(0xD) & IRQ_CA2,
            0,
            "IRQ_CA2 must be cleared by ORA read in non-independent mode"
        );
    }

    #[test]
    fn ca2_non_independent_input_ifr_cleared_by_ora_write() {
        let mut via = device();
        via.set_ifr(IRQ_CA2);
        via.write(0xC, PCR_CA2_INPUT_NEGATIVE_EDGE);
        via.write(0x1, 0x00);
        assert_eq!(
            via.peek(0xD) & IRQ_CA2,
            0,
            "IRQ_CA2 must be cleared by ORA write in non-independent mode"
        );
    }

    #[test]
    fn cb2_independent_input_ifr_not_cleared_by_orb_read() {
        let mut via = device();
        via.set_ifr(IRQ_CB2);
        via.write(0xC, PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.read(0x0);
        assert_ne!(
            via.peek(0xD) & IRQ_CB2,
            0,
            "IRQ_CB2 must not be cleared by ORB read in independent mode"
        );
    }

    #[test]
    fn cb2_independent_input_ifr_not_cleared_by_orb_write() {
        let mut via = device();
        via.set_ifr(IRQ_CB2);
        via.write(0xC, PCR_CB2_INDEPENDENT_INTERRUPT_INPUT_NEGATIVE_EDGE);
        via.write(0x0, 0x00);
        assert_ne!(
            via.peek(0xD) & IRQ_CB2,
            0,
            "IRQ_CB2 must not be cleared by ORB write in independent mode"
        );
    }

    #[test]
    fn cb2_non_independent_input_ifr_cleared_by_orb_read() {
        let mut via = device();
        via.set_ifr(IRQ_CB2);
        via.write(0xC, PCR_CB2_INPUT_NEGATIVE_EDGE);
        via.read(0x0);
        assert_eq!(
            via.peek(0xD) & IRQ_CB2,
            0,
            "IRQ_CB2 must be cleared by ORB read in non-independent mode"
        );
    }

    #[test]
    fn cb2_non_independent_input_ifr_cleared_by_orb_write() {
        let mut via = device();
        via.set_ifr(IRQ_CB2);
        via.write(0xC, PCR_CB2_INPUT_NEGATIVE_EDGE);
        via.write(0x0, 0x00);
        assert_eq!(
            via.peek(0xD) & IRQ_CB2,
            0,
            "IRQ_CB2 must be cleared by ORB write in non-independent mode"
        );
    }

    // --- Manual output modes ---

    #[test]
    fn ca2_manual_low_sends_ca2_low_message_on_pcr_write() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xC, PCR_CA2_OUTPUT_LOW);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("RCA2"),
            "expected RCA2 after PCR manual-low write, got: {s}"
        );
        assert!(!via.ca2);
    }

    #[test]
    fn ca2_manual_high_sends_ca2_high_message_on_pcr_write() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        // ca2 starts false by default
        via.write(0xC, PCR_CA2_MANUAL_HIGH_OUTPUT);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("SCA2"),
            "expected SCA2 after PCR manual-high write, got: {s}"
        );
        assert!(via.ca2);
    }

    #[test]
    fn cb2_manual_low_sends_cb2_low_message_on_pcr_write() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.write(0xC, PCR_CB2_OUTPUT_LOW);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("RCB2"),
            "expected RCB2 after PCR manual-low write, got: {s}"
        );
        assert!(!via.cb2);
    }

    #[test]
    fn cb2_manual_high_sends_cb2_high_message_on_pcr_write() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        // cb2 starts false by default
        via.write(0xC, PCR_CB2_MANUAL_HIGH_OUTPUT);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("SCB2"),
            "expected SCB2 after PCR manual-high write, got: {s}"
        );
        assert!(via.cb2);
    }

    // --- CA2 read handshake ---

    #[test]
    fn ca2_handshake_output_asserts_on_ora_read() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xC, PCR_CA2_HANDSHAKE_OUTPUT);
        collect_bytes(&mut remote); // drain any PCR-triggered messages
        via.read(0x1);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("RCA2"),
            "expected RCA2 after ORA read in handshake mode, got: {s}"
        );
        assert!(!via.ca2);
    }

    #[test]
    fn ca2_handshake_output_releases_on_ca1_active_edge() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.ca1 = true; // start high so falling edge triggers
        via.write(0xC, PCR_CA2_HANDSHAKE_OUTPUT | PCR_CA1_INPUT_NEGATIVE_EDGE);
        collect_bytes(&mut remote);
        via.read(0x1); // assert CA2 low
        collect_bytes(&mut remote); // drain RCA2
        send_bytes(&via, &tx, "RCA1"); // CA1 falling edge — active edge in neg-edge mode
        via.tick(1);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("SCA2"),
            "expected SCA2 after CA1 active edge releases handshake, got: {s}"
        );
        assert!(via.ca2);
    }

    #[test]
    fn ca2_handshake_not_triggered_by_ora_nh_read() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xC, PCR_CA2_HANDSHAKE_OUTPUT);
        collect_bytes(&mut remote);
        via.read(0xF); // ORA no-handshake
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            !s.contains("RCA2"),
            "RCA2 must not be sent on ORA_NH read, got: {s}"
        );
        assert!(via.ca2, "ca2 must remain high after ORA_NH read");
    }

    #[test]
    fn ca2_handshake_output_not_asserted_when_already_low() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = false; // already asserted
        via.write(0xC, PCR_CA2_HANDSHAKE_OUTPUT);
        collect_bytes(&mut remote);
        via.read(0x1);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            !s.contains("RCA2"),
            "RCA2 must not be sent redundantly when already low, got: {s}"
        );
    }

    // --- CA2 write handshake ---

    #[test]
    fn ca2_handshake_output_asserts_on_ora_write() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.write(0xC, PCR_CA2_HANDSHAKE_OUTPUT);
        collect_bytes(&mut remote);
        via.write(0x1, 0x00);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("RCA2"),
            "expected RCA2 after ORA write in handshake mode, got: {s}"
        );
        assert!(!via.ca2);
    }

    #[test]
    fn ca2_write_handshake_releases_on_ca1_active_edge() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.ca2 = true;
        via.ca1 = true;
        via.write(0xC, PCR_CA2_HANDSHAKE_OUTPUT | PCR_CA1_INPUT_NEGATIVE_EDGE);
        collect_bytes(&mut remote);
        via.write(0x1, 0x00); // assert CA2 low
        collect_bytes(&mut remote);
        send_bytes(&via, &tx, "RCA1");
        via.tick(1);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("SCA2"),
            "expected SCA2 after CA1 active edge, got: {s}"
        );
        assert!(via.ca2);
    }

    // --- CA2 pulse mode ---

    #[test]
    fn ca2_pulse_output_on_ora_read_sends_low_then_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xC, PCR_CA2_PULSE_OUTPUT);
        collect_bytes(&mut remote);
        via.read(0x1);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        let low_pos = s.find("RCA2").expect("expected RCA2 in pulse output");
        let high_pos = s.find("SCA2").expect("expected SCA2 in pulse output");
        assert!(
            low_pos < high_pos,
            "RCA2 must precede SCA2 in pulse sequence"
        );
    }

    #[test]
    fn ca2_pulse_output_on_ora_write_sends_low_then_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xC, PCR_CA2_PULSE_OUTPUT);
        collect_bytes(&mut remote);
        via.write(0x1, 0x00);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        let low_pos = s.find("RCA2").expect("expected RCA2 in pulse output");
        let high_pos = s.find("SCA2").expect("expected SCA2 in pulse output");
        assert!(
            low_pos < high_pos,
            "RCA2 must precede SCA2 in pulse sequence"
        );
    }

    #[test]
    fn ca2_pulse_output_not_triggered_by_ora_nh() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xC, PCR_CA2_PULSE_OUTPUT);
        collect_bytes(&mut remote);
        via.read(0xF); // ORA no-handshake
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            !s.contains("RCA2"),
            "RCA2 must not be sent on ORA_NH read, got: {s}"
        );
        assert!(
            !s.contains("SCA2"),
            "SCA2 must not be sent on ORA_NH read, got: {s}"
        );
    }

    // --- CB2 write handshake ---

    #[test]
    fn cb2_handshake_output_asserts_on_orb_write() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.write(0xC, PCR_CB2_HANDSHAKE_OUTPUT);
        collect_bytes(&mut remote);
        via.write(0x0, 0x00);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("RCB2"),
            "expected RCB2 after ORB write in handshake mode, got: {s}"
        );
        assert!(!via.cb2);
    }

    #[test]
    fn cb2_handshake_output_releases_on_cb1_active_edge() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.cb1 = true;
        via.write(0xC, PCR_CB2_HANDSHAKE_OUTPUT | PCR_CB1_INPUT_NEGATIVE_EDGE);
        collect_bytes(&mut remote);
        via.write(0x0, 0x00); // assert CB2 low
        collect_bytes(&mut remote);
        send_bytes(&via, &tx, "RCB1"); // CB1 falling edge — active in neg-edge mode
        via.tick(1);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            s.contains("SCB2"),
            "expected SCB2 after CB1 active edge releases handshake, got: {s}"
        );
        assert!(via.cb2);
    }

    #[test]
    fn cb2_handshake_output_not_triggered_by_orb_read() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.cb2 = true;
        via.write(0xC, PCR_CB2_HANDSHAKE_OUTPUT);
        collect_bytes(&mut remote);
        via.read(0x0); // ORB read — must NOT trigger CB2
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(
            !s.contains("RCB2"),
            "RCB2 must not be sent on ORB read, got: {s}"
        );
        assert!(via.cb2, "cb2 must remain high after ORB read");
    }

    // --- CB2 pulse mode ---

    #[test]
    fn cb2_pulse_output_on_orb_write_sends_low_then_high() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xC, PCR_CB2_PULSE_OUTPUT);
        collect_bytes(&mut remote);
        via.write(0x0, 0x00);
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        let low_pos = s.find("RCB2").expect("expected RCB2 in pulse output");
        let high_pos = s.find("SCB2").expect("expected SCB2 in pulse output");
        assert!(
            low_pos < high_pos,
            "RCB2 must precede SCB2 in pulse sequence"
        );
    }

    // --- PA/PB input latching ---

    #[test]
    fn pa_latch_disabled_reads_live_input() {
        let mut via = device();
        // ACR bit 0 clear — live input_a is returned.
        via.input_a = 0xAB;
        assert_eq!(via.read(0x1), 0xAB);
    }

    #[test]
    fn pa_latch_enabled_reads_captured_value_not_live_input() {
        let mut via = device();
        via.write(0xB, ACR_PA_LATCH_ENABLE);
        via.input_a = 0xAB;
        via.ira_latch = 0x55;
        assert_eq!(
            via.read(0x1),
            0x55,
            "latch value must be returned, not live input"
        );
    }

    #[test]
    fn pa_latch_captures_on_ca1_active_edge() {
        let mut via = device();
        via.write(0xB, ACR_PA_LATCH_ENABLE);
        via.write(0xC, PCR_CA1_INPUT_NEGATIVE_EDGE);
        via.ca1 = true;
        via.input_a = 0xCD;
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'A',
            reset_c1: true,
            reset_c2: false,
        });
        assert_eq!(
            via.ira_latch, 0xCD,
            "ira_latch must capture input_a on CA1 active edge"
        );
    }

    #[test]
    fn pa_latch_does_not_capture_on_inactive_ca1_edge() {
        let mut via = device();
        via.write(0xB, ACR_PA_LATCH_ENABLE);
        via.write(0xC, PCR_CA1_INPUT_NEGATIVE_EDGE);
        via.ca1 = false; // already low — no edge when we send low again
        via.input_a = 0xCD;
        via.ira_latch = 0x11; // sentinel
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'A',
            reset_c1: true,
            reset_c2: false,
        });
        assert_eq!(
            via.ira_latch, 0x11,
            "ira_latch must not change when CA1 level does not change"
        );
    }

    #[test]
    fn pa_latch_enabled_ora_nh_also_reads_latch() {
        let mut via = device();
        via.write(0xB, ACR_PA_LATCH_ENABLE);
        via.input_a = 0xAB;
        via.ira_latch = 0x55;
        assert_eq!(
            via.read(0xF),
            0x55,
            "ORA_NH must also return latch value when latch is enabled"
        );
    }

    #[test]
    fn pb_latch_disabled_reads_live_input() {
        let mut via = device();
        via.input_b = 0xAB;
        assert_eq!(via.read(0x0), 0xAB);
    }

    #[test]
    fn pb_latch_enabled_reads_captured_value_not_live_input() {
        let mut via = device();
        via.write(0xB, ACR_PB_LATCH_ENABLE);
        via.input_b = 0xAB;
        via.irb_latch = 0x55;
        assert_eq!(
            via.read(0x0),
            0x55,
            "latch value must be returned, not live input"
        );
    }

    #[test]
    fn pb_latch_captures_on_cb1_active_edge() {
        let mut via = device();
        via.write(0xB, ACR_PB_LATCH_ENABLE);
        via.write(0xC, PCR_CB1_INPUT_NEGATIVE_EDGE);
        via.cb1 = true;
        via.input_b = 0xCD;
        via.apply_message(ViaProtocolMessage::ResetCtrl {
            port: b'B',
            reset_c1: true,
            reset_c2: false,
        });
        assert_eq!(
            via.irb_latch, 0xCD,
            "irb_latch must capture input_b on CB1 active edge"
        );
    }

    #[test]
    fn pa_latch_captures_via_transport_in_same_tick() {
        // Validates the full protocol path: port state and CA1 edge arriving via transport
        // in the same tick — port update must precede the capture.
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xB, ACR_PA_LATCH_ENABLE);
        via.write(0xC, PCR_CA1_INPUT_POSITIVE_EDGE); // positive edge
        // Send port A update then CA1 rising edge in a single burst.
        send_bytes(&via, &tx, "A3F CA11");
        via.tick(1); // poll_transports processes both messages in order
        assert_eq!(
            via.ira_latch, 0x3F,
            "ira_latch must capture the value from the same-tick port update"
        );
        assert_eq!(via.read(0x1), 0x3F, "ORA read must return latched value");
    }

    #[test]
    fn pa_latch_holds_value_after_subsequent_port_update() {
        // Validates that the latch retains its captured value when input_a subsequently changes.
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xB, ACR_PA_LATCH_ENABLE);
        via.write(0xC, PCR_CA1_INPUT_POSITIVE_EDGE);
        // Capture 0x3F via CA1 rising edge.
        send_bytes(&via, &tx, "A3F CA11");
        via.tick(1);
        // Port A changes after the latch was captured.
        send_bytes(&via, &tx, "AFF");
        via.tick(1);
        assert_eq!(
            via.read(0x1),
            0x3F,
            "latched value must be held despite subsequent port update"
        );
    }

    #[test]
    fn pb_latch_captures_via_transport_in_same_tick() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xB, ACR_PB_LATCH_ENABLE);
        via.write(0xC, PCR_CB1_INPUT_POSITIVE_EDGE);
        send_bytes(&via, &tx, "B5A SCB1");
        via.tick(1);
        assert_eq!(
            via.irb_latch, 0x5A,
            "irb_latch must capture the value from the same-tick port update"
        );
        assert_eq!(via.read(0x0), 0x5A, "ORB read must return latched value");
    }

    #[test]
    fn pb_latch_holds_value_after_subsequent_port_update() {
        let (mut via, mut remote, tx) = device_with_pipe();
        drain_state_dump(&mut via, &mut remote);
        via.write(0xB, ACR_PB_LATCH_ENABLE);
        via.write(0xC, PCR_CB1_INPUT_POSITIVE_EDGE);
        send_bytes(&via, &tx, "B5A SCB1");
        via.tick(1);
        send_bytes(&via, &tx, "BFF");
        via.tick(1);
        assert_eq!(
            via.read(0x0),
            0x5A,
            "latched value must be held despite subsequent port update"
        );
    }

    // --- Shift register ---

    fn sr_device_with_pipe_and_mode(
        acr: u8,
    ) -> (Via6522, InternalPipeTransport, Sender<TransportEvent>) {
        let (mut via, remote, tx) = device_with_pipe();
        via.write(0xB, acr);
        (via, remote, tx)
    }

    fn drain_state_dump(via: &mut Via6522, remote: &mut InternalPipeTransport) {
        via.tick(1);
        collect_bytes(remote);
    }

    #[test]
    fn sr_disabled_mode_is_noop() {
        let mut via = device();
        via.write(0xB, SR_MODE_DISABLED); // ACR SR mode = 000
        via.write(0xA, 0xAB); // write SR data
        for _ in 0..20 {
            via.tick(1);
        }
        assert_eq!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR should not fire when disabled"
        );
        assert_eq!(via.sr_count, 0);
        assert_eq!(via.peek(0xA), 0xAB);
    }

    #[test]
    fn sr_shift_out_t2_sends_cb1_cb2_messages() {
        let (mut via, mut remote, _tx) = sr_device_with_pipe_and_mode(SR_MODE_OUT_T2);
        drain_state_dump(&mut via, &mut remote);

        // Load T2 = 2, write SR to start (ACR already set).
        via.write(0x8, 2u8);
        via.write(0x9, 0x00); // T2 starts
        via.write(0xA, 0b10110100); // MSB=1,1,0,1,1,0,1,0 → shifts out MSB first

        // 8 T2 underflows → 8 SR clocks. Each clock: CB1 low + optional CB2 + CB1 high.
        for _ in 0..8 {
            via.tick(2); // T2 underflow fires sr_clock
        }

        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        let actual: Vec<&str> = s.split_ascii_whitespace().collect();
        let expected: Vec<&str> = "RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 RCB1 SCB2 SCB1 \
                                   RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 RCB2 SCB1"
            .split_ascii_whitespace()
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn sr_shift_out_ext_sends_cb2_messages() {
        let (mut via, mut remote, tx) = sr_device_with_pipe_and_mode(SR_MODE_OUT_EXT);
        drain_state_dump(&mut via, &mut remote);
        via.write(0xA, 0b10110100); // MSB=1,1,0,1,1,0,1,0 → shifts out MSB first
        for _ in 0..8 {
            send_bytes(&via, &tx, " RCB1");
            via.tick(5);
            send_bytes(&via, &tx, " SCB1");
        }
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert_eq!(s.trim(), "SCB2 RCB2 SCB2 SCB2 RCB2 SCB2 RCB2 RCB2");
    }

    #[test]
    fn sr_shift_out_t2_sets_ifr_after_8_clocks() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0x00);
        via.write(0xA, 0xAA);
        for _ in 0..8 {
            via.tick(2);
        }
        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 T2 underflows"
        );
    }

    #[test]
    fn sr_shift_out_t2_stops_after_8_bits() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0x00);
        via.write(0xA, 0xFF);
        for _ in 0..8 {
            via.tick(2);
        }
        assert_eq!(
            via.sr_count, 0,
            "sr_count must be zero after self-terminating mode completes"
        );
    }

    #[test]
    fn sr_shift_out_free_t2_continues_indefinitely() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_FREE_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0x00);
        via.write(0xA, 0x55);
        for _ in 0..16 {
            via.tick(1);
        }
        assert!(
            via.sr_t2_restart,
            "expect T2 restart flag for free-running mode"
        );
    }

    #[test]
    fn sr_shift_out_free_t2_never_sets_ifr() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_FREE_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0x00);
        via.write(0xA, 0xAA);
        // Run for two full 8-bit cycles.
        for _ in 0..8 {
            via.tick(2);
        }
        via.tick(1); // trigger restart
        for _ in 0..8 {
            via.tick(2);
        }
        assert_eq!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must never be set in free-running OUT_FREE_T2 mode"
        );
    }

    #[test]
    fn sr_shift_out_free_t2_sends_cb1_cb2_messages() {
        let (mut via, mut remote, _tx) = sr_device_with_pipe_and_mode(SR_MODE_OUT_FREE_T2);
        drain_state_dump(&mut via, &mut remote);
        via.write(0x8, 5u8);
        via.write(0x9, 0);
        via.write(0xA, 0b10110100); // MSB=1,1,0,1,1,0,1,0 → shifts out MSB first
        for _ in 0..8 {
            via.tick(5);
        }
        via.tick(1);
        for _ in 0..8 {
            via.tick(5);
        }
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        let actual: Vec<&str> = s.trim().split_ascii_whitespace().collect();
        let expected: Vec<&str> = "RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 RCB1 SCB2 SCB1 \
                                   RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 RCB2 SCB1 \
                                   RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 RCB1 SCB2 SCB1 \
                                   RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 RCB2 SCB1"
            .split_ascii_whitespace()
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn sr_shift_in_ext_clk_captures_cb2() {
        let (mut via, mut remote, _tx) = sr_device_with_pipe_and_mode(SR_MODE_IN_EXT);
        drain_state_dump(&mut via, &mut remote);

        via.write(0xA, 0x00); // start SR shift-in

        // Clock in byte 0b10110010 by toggling CB2 then sending CB1 rising edge.
        // Order: MSB first, so bit7=1, bit6=0, bit5=1, bit4=1, bit3=0, bit2=0, bit1=1, bit0=0
        let bits = [1u8, 0, 1, 1, 0, 0, 1, 0];
        for bit in bits {
            // CB1 back low (not a clock).
            via.apply_message(ViaProtocolMessage::ResetCtrl {
                port: b'B',
                reset_c1: true,
                reset_c2: false,
            });
            via.cb2 = bit != 0;
            // CB1 rising edge clocks the SR.
            via.apply_message(ViaProtocolMessage::SetCtrl {
                port: b'B',
                set_c1: true,
                set_c2: false,
            });
        }

        assert_eq!(
            via.sr, 0b10110010,
            "shifted-in byte mismatch: got 0x{:02X}",
            via.sr
        );
        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 external clocks"
        );
    }

    #[test]
    fn sr_shift_in_phi2() {
        let mut via = device();
        via.write(0xB, SR_MODE_IN_PHI2);
        via.read(0xa);
        let b = 0b11010010;
        for i in 0..8 {
            let mask = 1u8 << (7 - i);
            via.cb2 = b & mask != 0;
            via.tick(1);
        }
        assert_eq!(via.peek(0xa), b);
        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 PHI2 ticks"
        );
    }

    #[test]
    fn sr_shift_in_t2() {
        let mut via = device();
        via.write(0xb, SR_MODE_IN_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0);
        via.read(0xa);
        let b = 0b11010010;
        for i in 0..8 {
            let mask = 1u8 << (7 - i);
            via.cb2 = b & mask != 0;
            via.tick(2);
        }
        assert_eq!(
            via.peek(0xa),
            b,
            "expected {b:02x} got {:02x}",
            via.peek(0xa)
        );
        assert_ne!(
            via.peek(0xd) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 PHI2 ticks"
        );
    }

    #[test]
    fn sr_shift_out_phi2_sends_cb1_cb2_messages() {
        let (mut via, mut remote, _tx) = sr_device_with_pipe_and_mode(SR_MODE_OUT_PHI2);
        drain_state_dump(&mut via, &mut remote);

        via.write(0xA, 0b10110100); // write SR to start shifting out

        for _ in 0..8 {
            via.tick(1);
        }

        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        let actual: Vec<&str> = s.trim().split_ascii_whitespace().collect();
        let expected: Vec<&str> = "RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 \
                                   RCB1 SCB2 SCB1 RCB1 RCB2 SCB1 RCB1 SCB2 SCB1 \
                                   RCB1 RCB2 SCB1 RCB1 RCB2 SCB1"
            .split_ascii_whitespace()
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn sr_shift_out_phi2_sets_ifr_after_8_ticks() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_PHI2);
        via.write(0xA, 0xAA);
        for _ in 0..9 {
            via.tick(1);
        }
        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 PHI2 ticks"
        );
    }

    #[test]
    fn sr_shift_out_phi2_stops_after_8_bits() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_PHI2);
        via.write(0xA, 0xFF);
        for _ in 0..9 {
            via.tick(1);
        }
        assert_eq!(
            via.sr_count, 0,
            "sr_count must be zero after PHI2 shift-out completes"
        );
    }

    #[test]
    fn sr_in_ext_data_captured_via_transport() {
        let (mut via, mut remote, tx) = sr_device_with_pipe_and_mode(SR_MODE_IN_EXT);
        drain_state_dump(&mut via, &mut remote);

        via.write(0xA, 0x00); // start shift-in
        collect_bytes(&mut remote);

        let data = 0b10110100u8;
        for i in 0..8 {
            let bit = (data >> (7 - i)) & 1;
            send_bytes(&via, &tx, " RCB1");
            send_bytes(&via, &tx, if bit != 0 { " SCB2" } else { " RCB2" });
            send_bytes(&via, &tx, " SCB1");
            via.tick(1); // poll processes RCB1, CB2x, SCB1 in order
        }

        assert_eq!(
            via.peek(0xA),
            data,
            "shifted-in byte mismatch: expected 0x{data:02X} got 0x{:02X}",
            via.peek(0xA)
        );
        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 external clocks"
        );
    }

    #[test]
    fn sr_in_t2_data_captured_via_transport() {
        let (mut via, mut remote, tx) = sr_device_with_pipe_and_mode(SR_MODE_IN_T2);
        drain_state_dump(&mut via, &mut remote);

        via.write(0x8, 2u8); // T2 period = 2 cycles
        via.read(0xA); // sr_start → RCB1 sent, T2 begins counting
        collect_bytes(&mut remote); // drain RCB1

        let data = 0b10110100u8;
        for i in 0..8 {
            let bit = (data >> (7 - i)) & 1;
            // Pre-send CB2x so poll_transports at the top of tick captures it
            // before T2 underflows and calls sr_update(true).
            send_bytes(&via, &tx, if bit != 0 { " SCB2" } else { " RCB2" });
            via.tick(2); // T2 counts 2→0 → captures cb2, sends SCB1 + RCB1 (if not last)
            collect_bytes(&mut remote);
        }

        assert_eq!(
            via.peek(0xA),
            data,
            "shifted-in byte mismatch: expected 0x{data:02X} got 0x{:02X}",
            via.peek(0xA)
        );
        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 T2 clocks"
        );
    }

    #[test]
    fn sr_in_t2_sends_cb1_clock_to_peripheral() {
        let (mut via, mut remote, _tx) = sr_device_with_pipe_and_mode(SR_MODE_IN_T2);
        drain_state_dump(&mut via, &mut remote);

        via.write(0x8, 2u8);
        via.read(0xA); // sr_start → sr_update(false) → RCB1 sent
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(s.contains("RCB1"), "expected RCB1 after SR start, got: {s}");

        for _ in 0..7 {
            via.tick(2);
            let received = collect_bytes(&mut remote);
            let s = String::from_utf8_lossy(&received);
            assert!(s.contains("SCB1"), "expected SCB1 (rising) in: {s}");
            assert!(
                s.contains("RCB1"),
                "expected RCB1 (falling for next bit) in: {s}"
            );
        }

        via.tick(2); // 8th bit: rising edge only, no next falling
        let received = collect_bytes(&mut remote);
        let s = String::from_utf8_lossy(&received);
        assert!(s.contains("SCB1"), "expected SCB1 for last bit in: {s}");
        assert!(
            !s.contains("RCB1"),
            "unexpected RCB1 after last bit in: {s}"
        );
    }

    #[test]
    fn sr_in_phi2_data_captured_via_transport() {
        let (mut via, mut remote, tx) = sr_device_with_pipe_and_mode(SR_MODE_IN_PHI2);
        drain_state_dump(&mut via, &mut remote);

        via.read(0xA); // start shift-in
        collect_bytes(&mut remote);

        let data = 0b10110100u8;
        for i in 0..8 {
            let bit = (data >> (7 - i)) & 1;
            // Pre-send CB2x so poll_transports at the top of tick captures it
            // before the PHI2 rising edge calls sr_update(true).
            send_bytes(&via, &tx, if bit != 0 { " SCB2" } else { " RCB2" });
            via.tick(1); // falling edge (i=0) → RCB1; rising edge (i=1) → captures cb2, SCB1
            collect_bytes(&mut remote);
        }

        assert_eq!(
            via.peek(0xA),
            data,
            "shifted-in byte mismatch: expected 0x{data:02X} got 0x{:02X}",
            via.peek(0xA)
        );
        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 PHI2 ticks"
        );
    }

    #[test]
    fn sr_in_phi2_sends_cb1_clock_to_peripheral() {
        let (mut via, mut remote, _tx) = sr_device_with_pipe_and_mode(SR_MODE_IN_PHI2);
        drain_state_dump(&mut via, &mut remote);

        via.read(0xA); // start shift-in
        collect_bytes(&mut remote);

        for _ in 0..8 {
            via.tick(1); // falling edge (i=0) → RCB1; rising edge (i=1) → SCB1
            let received = collect_bytes(&mut remote);
            let s = String::from_utf8_lossy(&received);
            assert!(s.contains("RCB1"), "expected RCB1 in: {s}");
            assert!(s.contains("SCB1"), "expected SCB1 in: {s}");
        }
    }

    #[test]
    fn sr_out_ext_sets_ifr_after_8_clocks() {
        let (mut via, mut remote, tx) = sr_device_with_pipe_and_mode(SR_MODE_OUT_EXT);
        drain_state_dump(&mut via, &mut remote);

        via.write(0xA, 0xAA); // start shift-out
        collect_bytes(&mut remote);

        for _ in 0..8 {
            send_bytes(&via, &tx, " RCB1 SCB1");
            via.tick(1); // poll processes falling then rising edge; sr_count decrements
        }

        assert_ne!(
            via.peek(0xD) & IRQ_SR,
            0,
            "IRQ_SR must be set after 8 external clocks"
        );
    }

    // --- SR does not set T2/CB1/CB2 IFR bits ---

    #[test]
    fn sr_in_t2_does_not_set_t2_cb1_cb2_ifr_bits() {
        let mut via = device();
        via.write(0xB, SR_MODE_IN_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0x00);
        via.read(0xA);
        for _ in 0..8 {
            via.tick(2);
        }
        let ifr = via.peek(0xD);
        assert_eq!(
            ifr & IRQ_T2,
            0,
            "IRQ_T2  must not be set during IN_T2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB1,
            0,
            "IRQ_CB1 must not be set during IN_T2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB2,
            0,
            "IRQ_CB2 must not be set during IN_T2 shift"
        );
    }

    #[test]
    fn sr_out_t2_does_not_set_t2_cb1_cb2_ifr_bits() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0x00);
        via.write(0xA, 0xAA);
        for _ in 0..8 {
            via.tick(2);
        }
        let ifr = via.peek(0xD);
        assert_eq!(
            ifr & IRQ_T2,
            0,
            "IRQ_T2  must not be set during OUT_T2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB1,
            0,
            "IRQ_CB1 must not be set during OUT_T2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB2,
            0,
            "IRQ_CB2 must not be set during OUT_T2 shift"
        );
    }

    #[test]
    fn sr_out_free_t2_does_not_set_t2_cb1_cb2_ifr_bits() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_FREE_T2);
        via.write(0x8, 2u8);
        via.write(0x9, 0x00);
        via.write(0xA, 0xAA);
        for _ in 0..8 {
            via.tick(2);
        }
        via.tick(1); // trigger restart
        for _ in 0..8 {
            via.tick(2);
        }
        let ifr = via.peek(0xD);
        assert_eq!(
            ifr & IRQ_T2,
            0,
            "IRQ_T2  must not be set during OUT_FREE_T2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB1,
            0,
            "IRQ_CB1 must not be set during OUT_FREE_T2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB2,
            0,
            "IRQ_CB2 must not be set during OUT_FREE_T2 shift"
        );
    }

    #[test]
    fn sr_in_phi2_does_not_set_cb1_cb2_ifr_bits() {
        let mut via = device();
        via.write(0xB, SR_MODE_IN_PHI2);
        via.read(0xA);
        via.cb2 = true;
        for _ in 0..8 {
            via.tick(1);
        }
        let ifr = via.peek(0xD);
        assert_eq!(
            ifr & IRQ_CB1,
            0,
            "IRQ_CB1 must not be set during IN_PHI2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB2,
            0,
            "IRQ_CB2 must not be set during IN_PHI2 shift"
        );
    }

    #[test]
    fn sr_out_phi2_does_not_set_cb1_cb2_ifr_bits() {
        let mut via = device();
        via.write(0xB, SR_MODE_OUT_PHI2);
        via.write(0xA, 0xAA);
        for _ in 0..8 {
            via.tick(1);
        }
        let ifr = via.peek(0xD);
        assert_eq!(
            ifr & IRQ_CB1,
            0,
            "IRQ_CB1 must not be set during OUT_PHI2 shift"
        );
        assert_eq!(
            ifr & IRQ_CB2,
            0,
            "IRQ_CB2 must not be set during OUT_PHI2 shift"
        );
    }

    #[test]
    fn sr_in_ext_does_not_set_cb1_cb2_ifr_bits() {
        let (mut via, mut remote, tx) = sr_device_with_pipe_and_mode(SR_MODE_IN_EXT);
        drain_state_dump(&mut via, &mut remote);
        via.write(0xA, 0x00);
        collect_bytes(&mut remote);
        for _ in 0..8 {
            send_bytes(&via, &tx, " RCB1 SCB2 SCB1");
            via.tick(1);
        }
        let ifr = via.peek(0xD);
        assert_eq!(
            ifr & IRQ_CB1,
            0,
            "IRQ_CB1 must not be set during IN_EXT shift"
        );
        assert_eq!(
            ifr & IRQ_CB2,
            0,
            "IRQ_CB2 must not be set during IN_EXT shift"
        );
    }

    #[test]
    fn sr_out_ext_does_not_set_cb1_cb2_ifr_bits() {
        let (mut via, mut remote, tx) = sr_device_with_pipe_and_mode(SR_MODE_OUT_EXT);
        drain_state_dump(&mut via, &mut remote);
        via.write(0xA, 0xAA);
        collect_bytes(&mut remote);
        for _ in 0..8 {
            send_bytes(&via, &tx, " RCB1 SCB1");
            via.tick(1);
        }
        let ifr = via.peek(0xD);
        assert_eq!(
            ifr & IRQ_CB1,
            0,
            "IRQ_CB1 must not be set during OUT_EXT shift"
        );
        assert_eq!(
            ifr & IRQ_CB2,
            0,
            "IRQ_CB2 must not be set during OUT_EXT shift"
        );
    }

    // --- T2 pulse-counting ---

    #[test]
    fn t2_pulse_count_pb6_neg_transition_decrements_counter() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        via.write(0xB, ACR_T2_PB6_COUNT);
        via.write(0x8, 5u8);
        via.write(0x9, 0x00); // T2 = 5, starts
        drain_state_dump(&mut via, &mut remote);

        // PB6 high→low: negative transition should decrement counter.
        via.apply_message(ViaProtocolMessage::SetPort {
            port: b'B',
            port_mask: 0x40,
            set_c1: false,
            set_c2: false,
        }); // PB6=1
        via.apply_message(ViaProtocolMessage::ResetPort {
            port: b'B',
            port_mask: 0x40,
            reset_c1: false,
            reset_c2: false,
        }); // PB6=0

        assert_eq!(
            via.t2_counter, 4,
            "expected T2 counter = 4 after one PB6 neg transition"
        );
    }

    #[test]
    fn t2_pulse_count_fires_irq_on_underflow() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        via.write(0xE, 0xA0); // enable T2 IRQ
        via.write(0xB, ACR_T2_PB6_COUNT);
        via.write(0x8, 3u8);
        via.write(0x9, 0x00); // T2 = 3
        drain_state_dump(&mut via, &mut remote);

        for _ in 0..3 {
            via.apply_message(ViaProtocolMessage::SetPort {
                port: b'B',
                port_mask: 0x40,
                set_c1: false,
                set_c2: false,
            }); // PB6=1
            via.apply_message(ViaProtocolMessage::ResetPort {
                port: b'B',
                port_mask: 0x40,
                reset_c1: false,
                reset_c2: false,
            }); // PB6=0
        }

        assert_ne!(
            via.peek(0xD) & IRQ_T2,
            0,
            "IRQ_T2 must fire after 3 PB6 neg transitions"
        );
        assert!(via.irq_active());
        assert!(
            !via.t2_irq_armed,
            "IRQ arm must be cleared after pulse-count underflow"
        );
        assert!(
            via.t2_running,
            "counter must keep running after pulse-count underflow"
        );
    }

    #[test]
    fn t2_pulse_count_ignores_positive_transitions() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        via.write(0xB, ACR_T2_PB6_COUNT);
        via.write(0x8, 5u8);
        via.write(0x9, 0x00);
        drain_state_dump(&mut via, &mut remote);

        // PB6 low → high (positive transition) must not decrement.
        via.apply_message(ViaProtocolMessage::ResetPort {
            port: b'B',
            port_mask: 0x40,
            reset_c1: false,
            reset_c2: false,
        }); // PB6=0
        via.apply_message(ViaProtocolMessage::SetPort {
            port: b'B',
            port_mask: 0x40,
            set_c1: false,
            set_c2: false,
        }); // PB6=1

        assert_eq!(
            via.t2_counter, 5,
            "positive PB6 transition must not decrement T2 counter"
        );
    }

    #[test]
    fn t2_timed_mode_not_affected_by_pb6() {
        let (mut via, mut remote, _tx) = device_with_pipe();
        // ACR bit 5 clear → timed mode.
        via.write(0xB, 0x00);
        via.write(0x8, 100u8);
        via.write(0x9, 0x00);
        drain_state_dump(&mut via, &mut remote);

        via.apply_message(ViaProtocolMessage::SetPort {
            port: b'B',
            port_mask: 0x40,
            set_c1: false,
            set_c2: false,
        }); // PB6=1
        via.apply_message(ViaProtocolMessage::ResetPort {
            port: b'B',
            port_mask: 0x40,
            reset_c1: false,
            reset_c2: false,
        }); // PB6=0

        // Counter should still be near 100 (only a tick or two from handshake).
        assert!(
            via.t2_counter >= 98,
            "timed T2 must not be decremented by PB6 transitions"
        );
    }

    #[test]
    fn reset_clears_irq() {
        let mut device = device();
        device.ier = IRQ_CB1;
        device.ifr = IRQ_CB1;
        assert!(device.irq_active(), "expected IRQ active");
        device.reset();
        assert!(!device.irq_active(), "expected IRQ inactive after reset");
        assert_eq!(device.ifr_read(), 0);
        assert_eq!(device.ier, 0);
    }

    #[test]
    fn reset_preserves_peripheral_state() {
        let mut device = device();
        device.ca1 = true;
        device.ca2 = true;
        device.cb1 = true;
        device.cb2 = true;
        device.input_a = 0x55;
        device.input_b = 0xaa;
        device.reset();
        assert!(device.ca1, "expected CA1 set");
        assert!(device.ca2, "expected CA2 set");
        assert!(device.cb1, "expected CB1 set");
        assert!(device.cb2, "expected CB2 set");
        assert_eq!(device.input_a, 0x55);
        assert_eq!(device.input_b, 0xaa);
    }

    #[test]
    fn reset_preserves_unaffected_registers() {
        let mut device = device();
        device.t1_counter = 0x55aa;
        device.t1_latch = 0x55aa;
        device.t2_counter = 0xaa55;
        device.t2_latch_lo = 0x55;
        device.t2_latch_hi = 0xaa;
        device.sr = 0xd2;
        device.reset();
        assert_eq!(device.t1_counter, 0x55aa);
        assert_eq!(device.t1_latch, 0x55aa);
        assert_eq!(device.t2_counter, 0xaa55);
        assert_eq!(device.t2_latch_lo, 0x55);
        assert_eq!(device.t2_latch_hi, 0xaa);
        assert_eq!(device.sr, 0xd2);
    }

    // --- Exclusive peer: session ---

    /// A transport that records what the VIA sends, with a connection flag the test controls.
    struct RecordingTransport {
        sent: Arc<Mutex<Vec<u8>>>,
        connected: Arc<AtomicBool>,
    }

    impl Transport for RecordingTransport {
        fn send(&mut self, byte: u8) {
            self.sent.lock().unwrap().push(byte);
        }

        fn send_bytes(&mut self, bytes: &[u8]) -> bool {
            self.sent.lock().unwrap().extend_from_slice(bytes);
            true
        }

        fn is_connected(&self) -> bool {
            self.connected.load(Ordering::Acquire)
        }

        fn shutdown(&mut self) {
            self.connected.store(false, Ordering::Release);
        }
    }

    /// An exclusive VIA and the test's ends of its peer: bytes the VIA sent, the connection
    /// flag, the sender feeding the VIA's relay, and the device events it reported.
    struct ExclusiveFixture {
        via: Via6522,
        sent: Arc<Mutex<Vec<u8>>>,
        connected: Arc<AtomicBool>,
        tx: Sender<u8>,
        events: crate::ErrorReceiver,
    }

    impl ExclusiveFixture {
        fn new() -> Self {
            let sent = Arc::new(Mutex::new(Vec::new()));
            let connected = Arc::new(AtomicBool::new(true));
            let (tx, rx) = unbounded();
            let relay = ChannelRelay::spawn(rx, 256);
            let (error_sender, events) = crate::device_event_channel();
            let mut via = Via6522::new(DEVICE_NAME).with_address(0xC000);
            via.attach_exclusive_transport(
                Box::new(RecordingTransport {
                    sent: Arc::clone(&sent),
                    connected: Arc::clone(&connected),
                }),
                relay,
            );
            via.set_error_sender(error_sender);
            Self {
                via,
                sent,
                connected,
                tx,
                events,
            }
        }

        /// Feeds `bytes` from the peer and waits until the VIA's relay has buffered them all.
        fn feed(&mut self, bytes: &[u8]) {
            let relay_len = |via: &Via6522| match &via.peer {
                Peer::Exclusive(peer) => peer.relay.len(),
                _ => unreachable!(),
            };
            let expected = relay_len(&self.via) + bytes.len();
            for &b in bytes {
                self.tx.send(b).unwrap();
            }
            wait_until(
                || relay_len(&self.via) >= expected,
                "relay did not buffer the peer's bytes in time",
            );
        }

        /// Feeds `bytes` from the peer and ticks the VIA once to apply them.
        fn receive(&mut self, bytes: &[u8]) {
            self.feed(bytes);
            self.via.tick(1);
        }

        /// Takes every byte the VIA has sent so far.
        fn take_sent(&self) -> Vec<u8> {
            std::mem::take(&mut *self.sent.lock().unwrap())
        }

        fn in_session(&self) -> bool {
            match &self.via.peer {
                Peer::Exclusive(peer) => peer.in_session,
                _ => unreachable!(),
            }
        }
    }

    const HELLO: u8 = 0b1111_0001;
    const GOODBYE: u8 = 0b1111_0000;
    /// The state dump of a VIA with every port and control line low.
    const ZERO_STATE: [u8; 6] = [0x80, 0x00, 0x90, 0x84, 0x00, 0x94];

    #[test]
    fn exclusive_sends_nothing_before_hello() {
        let mut f = ExclusiveFixture::new();
        f.via.write(0xC002, 0xFF); // DDRB
        f.via.write(0xC000, 0x55); // ORB
        f.via.tick(4);
        f.via.reset();
        assert!(f.take_sent().is_empty());
        assert!(!f.in_session());
    }

    #[test]
    fn exclusive_hello_brings_a_state_dump() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO]);
        assert!(f.in_session());
        assert_eq!(f.take_sent(), ZERO_STATE);
    }

    #[test]
    fn exclusive_second_hello_brings_another_state_dump() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO]);
        f.take_sent();
        f.via.write(0xC003, 0xFF); // DDRA
        f.via.write(0xC001, 0xA5); // ORA
        f.take_sent();
        f.receive(&[HELLO]);
        assert!(f.in_session());
        assert_eq!(f.take_sent(), [0x80, 0xA5, 0x90, 0x84, 0x00, 0x94]);
    }

    #[test]
    fn exclusive_cpu_port_writes_are_sent_in_session() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO]);
        f.take_sent();
        f.via.write(0xC002, 0xFF); // DDRB: ORB (0) now drives every pin; no change
        f.via.write(0xC000, 0x55); // ORB
        assert_eq!(f.take_sent(), [0x84, 0x55]);
    }

    #[test]
    fn exclusive_peer_port_changes_are_applied_and_not_echoed() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO]);
        f.take_sent();
        // Port State A = 0x0F, Set Port B bits 0xF0, Reset Port B bits 0x30.
        f.receive(&[0x80, 0x0F, 0b1011_0100, 0xF0, 0b1010_0100, 0x30]);
        assert_eq!(f.via.read(0xC001), 0x0F);
        assert_eq!(f.via.read(0xC000), 0xC0);
        assert!(f.take_sent().is_empty());
    }

    #[test]
    fn exclusive_peer_control_changes_are_applied_and_not_echoed() {
        let mut f = ExclusiveFixture::new();
        f.via.write(0xC00C, 0x01); // PCR: CA1 active on the rising edge
        f.receive(&[HELLO]);
        f.take_sent();
        // Ctrl State A: CA1 high, CA2 high.
        f.receive(&[0b1001_0011]);
        assert!(f.via.ca1 && f.via.ca2);
        assert_ne!(f.via.peek(0xC00D) & IRQ_CA1, 0);
        // Reset Ctrl A: CA2; Set Ctrl B: CB1; Reset Ctrl B: CB1.
        f.receive(&[0b1100_0001, 0b1101_0110, 0b1100_0110]);
        assert!(f.via.ca1 && !f.via.ca2 && !f.via.cb1);
        assert!(f.take_sent().is_empty());
    }

    #[test]
    fn exclusive_cb2_handshake_released_by_peer_cb1_edge_is_sent() {
        let mut f = ExclusiveFixture::new();
        // PCR: CB1 active on the rising edge; CB2 handshake output (mode 100).
        f.via.write(0xC00C, 0x90);
        f.receive(&[HELLO]);
        f.take_sent();
        assert!(!f.via.cb2);
        f.receive(&[0b1101_0110]); // Set Ctrl B: CB1
        assert!(f.via.cb2);
        // Set Ctrl B: CB2, and no Ctrl State echo of CB1.
        assert_eq!(f.take_sent(), [0b1101_0101]);
    }

    #[test]
    fn exclusive_goodbye_ends_the_session() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO]);
        f.take_sent();
        f.receive(&[GOODBYE]);
        assert!(!f.in_session());
        f.via.write(0xC002, 0xFF);
        f.via.write(0xC000, 0x55);
        f.via.reset();
        assert!(f.take_sent().is_empty());
        // The peer's messages still apply outside a session.
        f.receive(&[0x80, 0x3C]);
        assert_eq!(f.via.read(0xC001), 0x3C);
    }

    #[test]
    fn exclusive_disconnected_transport_ends_the_session() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO]);
        f.take_sent();
        f.connected.store(false, Ordering::Release);
        f.via.tick(1);
        assert!(!f.in_session());
        f.via.write(0xC002, 0xFF);
        f.via.write(0xC000, 0x55);
        assert!(f.take_sent().is_empty());
    }

    #[test]
    fn exclusive_reset_in_session_sends_a_state_dump() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO]);
        f.take_sent();
        f.via.reset();
        assert!(f.in_session());
        assert_eq!(f.take_sent(), ZERO_STATE);
    }

    #[test]
    fn exclusive_unexpected_shift_reply_is_reported() {
        let mut f = ExclusiveFixture::new();
        f.receive(&[HELLO, 0b1110_1000, 0x42, 0b1110_1001]);
        for _ in 0..2 {
            match f.events.try_recv() {
                Ok(DeviceEvent::TransportError {
                    device,
                    error: TransportError::Protocol(message),
                }) => {
                    assert_eq!(device, f.via.identity());
                    assert!(message.contains("no shift pending"), "{message}");
                }
                other => panic!("expected a protocol error event, got {other:?}"),
            }
        }
        assert!(f.events.try_recv().is_err());
    }

    #[test]
    fn exclusive_peer_survives_reset() {
        let mut f = ExclusiveFixture::new();
        f.via.reset();
        f.receive(&[HELLO]);
        assert!(f.in_session());
        assert_eq!(f.take_sent(), ZERO_STATE);
    }

    // --- Exclusive peer: shift exchange ---

    const SHIFT_OUT: u8 = 0b1110_0000;
    const SHIFT_IN: u8 = 0b1110_0001;
    const SHIFT_OUT_FREE: u8 = 0b1110_0010;
    const REPLY_DRIVEN: u8 = 0b1110_1000;
    const REPLY_NOT_DRIVEN: u8 = 0b1110_1001;

    const SR: u16 = 0xC00A;
    const ACR: u16 = 0xC00B;
    const IFR: u16 = 0xC00D;

    const ACR_IN_T2: u8 = 0x04;
    const ACR_IN_PHI2: u8 = 0x08;
    const ACR_FREE_T2: u8 = 0x10;
    const ACR_OUT_T2: u8 = 0x14;
    const ACR_OUT_PHI2: u8 = 0x18;
    const ACR_OUT_EXT: u8 = 0x1C;

    impl ExclusiveFixture {
        /// A fixture whose peer has said Hello, with the state dump taken.
        fn after_hello() -> Self {
            let mut f = Self::new();
            f.receive(&[HELLO]);
            f.take_sent();
            f
        }

        fn ticks(&mut self, n: u32) {
            for _ in 0..n {
                self.via.tick(1);
            }
        }

        fn ifr2(&self) -> bool {
            self.via.peek(IFR) & IRQ_SR != 0
        }

        /// Takes the next device event, which must be a protocol error, and returns its text.
        fn protocol_error(&mut self) -> String {
            match self.events.try_recv() {
                Ok(DeviceEvent::TransportError {
                    error: TransportError::Protocol(message),
                    ..
                }) => message,
                other => panic!("expected a protocol error event, got {other:?}"),
            }
        }

        fn no_events(&mut self) {
            if let Ok(event) = self.events.try_recv() {
                panic!("unexpected device event {event:?}");
            }
        }
    }

    #[test]
    fn exclusive_shift_out_sends_one_shift_out_and_no_edges() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_OUT_PHI2);
        f.via.write(SR, 0xA5);
        assert_eq!(f.take_sent(), [SHIFT_OUT, 0xA5]);
        f.receive(&[REPLY_NOT_DRIVEN]);
        f.ticks(15);
        assert!(f.ifr2());
        assert!(f.take_sent().is_empty());
        assert_eq!(f.via.peek(SR), 0xA5);
        assert!(f.via.cb2, "CB2 holds the last bit shifted out");
        f.no_events();
    }

    #[test]
    fn exclusive_shift_in_loads_the_replied_byte() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        assert_eq!(f.take_sent(), [SHIFT_IN]);
        f.receive(&[REPLY_DRIVEN, 0x5B]);
        f.ticks(15);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0x5B);
        assert!(f.via.cb2, "CB2 holds the last bit the peer drove");
        f.no_events();
    }

    /// Starts a shift in `acr`'s mode with the reply already received, and checks IFR2 sets on
    /// exactly the `duration`th cycle.
    fn check_shift_duration(acr: u8, t2_latch_lo: u8, duration: u32) {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(0xC008, t2_latch_lo);
        f.via.write(ACR, acr);
        f.via.write(SR, 0x3C);
        f.feed(&[REPLY_NOT_DRIVEN]);
        f.ticks(duration - 1);
        assert!(
            !f.ifr2(),
            "ACR {acr:#04x}: IFR2 set before {duration} cycles"
        );
        f.ticks(1);
        assert!(
            f.ifr2(),
            "ACR {acr:#04x}: IFR2 not set after {duration} cycles"
        );
    }

    #[test]
    fn exclusive_shift_takes_the_hardware_duration() {
        check_shift_duration(ACR_OUT_PHI2, 7, 16);
        check_shift_duration(ACR_IN_PHI2, 7, 16);
        check_shift_duration(ACR_OUT_T2, 3, 16 * 5);
        check_shift_duration(ACR_IN_T2, 0, 16 * 2);
    }

    #[test]
    fn exclusive_shift_waits_for_a_due_reply_before_ifr2() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.ticks(40);
        assert!(!f.ifr2());
        f.receive(&[REPLY_DRIVEN, 0x81]);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0x81);
    }

    #[test]
    fn exclusive_not_driven_reply_loads_the_held_cb2_level() {
        for (cb2_state, expected) in [(0b1101_0101, 0xFF), (0b1100_0101, 0x00)] {
            let mut f = ExclusiveFixture::after_hello();
            f.via.write(ACR, ACR_IN_PHI2);
            f.receive(&[cb2_state]); // Set or Reset Ctrl B: CB2
            f.via.read(SR);
            f.receive(&[REPLY_NOT_DRIVEN]);
            f.ticks(15);
            assert!(f.ifr2());
            assert_eq!(f.via.peek(SR), expected);
        }
    }

    #[test]
    fn exclusive_shift_without_a_session_completes_as_not_driven() {
        let mut f = ExclusiveFixture::new();
        f.via.write(ACR, ACR_IN_PHI2);
        f.receive(&[0b1101_0101]); // Set Ctrl B: CB2
        f.via.read(SR);
        f.ticks(16);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0xFF);
        assert!(f.take_sent().is_empty());
        f.no_events();
    }

    #[test]
    fn exclusive_sr_read_waits_for_a_reply_still_in_flight() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.ticks(16);
        assert!(!f.ifr2());
        // Firmware that waits a fixed number of cycles reads the SR now; the reply is late.
        let tx = f.tx.clone();
        let peer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            tx.send(REPLY_DRIVEN).unwrap();
            tx.send(0x6D).unwrap();
        });
        assert_eq!(f.via.read(SR), 0x6D);
        peer.join().unwrap();
        // The read started the next shift-in.
        assert_eq!(f.take_sent(), [SHIFT_IN, SHIFT_IN]);
        f.no_events();
    }

    #[test]
    fn exclusive_sr_access_before_the_duration_completes_the_pending_shift() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.receive(&[REPLY_DRIVEN, 0x42]);
        f.ticks(2);
        assert_eq!(f.via.read(SR), 0x42);
        // The access cleared IFR2 for the shift it started.
        assert!(!f.ifr2());
        f.no_events();
    }

    #[test]
    fn exclusive_sr_access_completes_a_shift_even_with_the_sr_turned_off() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.receive(&[REPLY_DRIVEN, 0x99]);
        f.via.write(ACR, 0x00);
        assert_eq!(f.via.read(SR), 0x99);
        assert_eq!(f.take_sent(), [SHIFT_IN]);
    }

    #[test]
    fn exclusive_missing_reply_times_out_and_the_late_reply_is_discarded() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.reply_timeout = Duration::from_millis(5);
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        let start = Instant::now();
        // CB2 is low, so not driven reads 0x00. The read starts another shift-in.
        assert_eq!(f.via.read(SR), 0x00);
        assert!(start.elapsed() >= Duration::from_millis(5));
        assert!(f.protocol_error().contains("no shift reply within 5 ms"));
        // The late reply is dropped; the next one answers the new shift.
        f.receive(&[REPLY_DRIVEN, 0x11, REPLY_DRIVEN, 0x22]);
        f.ticks(15);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0x22);
        f.no_events();
    }

    #[test]
    fn exclusive_missing_reply_times_out_for_firmware_polling_ifr2() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.reply_timeout = Duration::from_millis(5);
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.ticks(16);
        std::thread::sleep(Duration::from_millis(10));
        f.ticks(1);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0x00);
        assert!(f.protocol_error().contains("no shift reply"));
        // The late reply is discarded, not reported.
        f.receive(&[REPLY_DRIVEN, 0x11]);
        f.no_events();
    }

    #[test]
    fn exclusive_goodbye_completes_a_pending_shift_as_not_driven() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.receive(&[GOODBYE]);
        f.ticks(15);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0x00);
        f.no_events();
    }

    #[test]
    fn exclusive_closed_pipe_ends_the_wait_at_once() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.connected.store(false, Ordering::Release);
        let start = Instant::now();
        assert_eq!(f.via.read(SR), 0x00);
        assert!(start.elapsed() < Duration::from_millis(50));
        f.no_events();
    }

    #[test]
    fn exclusive_hello_completes_a_pending_shift_as_not_driven() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.receive(&[HELLO]);
        f.ticks(15);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0x00);
        // A reply to the abandoned request is unexpected in the new session.
        f.receive(&[REPLY_NOT_DRIVEN]);
        assert!(f.protocol_error().contains("no shift pending"));
    }

    #[test]
    fn exclusive_reset_discards_the_reply_of_a_dropped_shift() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.via.reset();
        f.take_sent();
        f.via.write(ACR, ACR_IN_PHI2);
        f.via.read(SR);
        f.receive(&[REPLY_DRIVEN, 0x11, REPLY_DRIVEN, 0x33]);
        f.ticks(15);
        assert_eq!(f.via.peek(SR), 0x33);
        f.no_events();
    }

    #[test]
    fn exclusive_driven_reply_to_a_shift_out_is_a_bus_conflict() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_OUT_PHI2);
        f.via.write(SR, 0x0F);
        f.receive(&[REPLY_DRIVEN, 0xF0]);
        assert!(f.protocol_error().contains("bus conflict"));
        f.ticks(15);
        assert!(f.ifr2());
        assert_eq!(f.via.peek(SR), 0x0F);
    }

    #[test]
    fn exclusive_free_running_rotates_without_replies_or_ifr2() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(0xC008, 2); // T2 latch low: N = 2, so 64 cycles per rotation
        f.via.write(ACR, ACR_FREE_T2);
        f.via.write(SR, 0x81);
        assert_eq!(f.take_sent(), [SHIFT_OUT_FREE, 0x81]);
        for _ in 0..3 {
            f.ticks(63);
            assert!(f.take_sent().is_empty());
            f.ticks(1);
            assert_eq!(f.take_sent(), [SHIFT_OUT_FREE, 0x81]);
        }
        assert!(!f.ifr2());
        // An SR write starts a fresh rotation with the new byte, without a duplicate.
        f.via.write(SR, 0x7E);
        assert_eq!(f.take_sent(), [SHIFT_OUT_FREE, 0x7E]);
        // Leaving the mode stops the rotations.
        f.via.write(ACR, 0x00);
        f.ticks(200);
        assert!(f.take_sent().is_empty());
        f.no_events();
    }

    #[test]
    fn exclusive_external_clock_modes_use_edges() {
        let mut f = ExclusiveFixture::after_hello();
        f.via.write(ACR, ACR_OUT_EXT);
        f.via.write(SR, 0x80);
        assert!(f.take_sent().is_empty());
        // The peer clocks CB1; the first falling edge puts bit 7 on CB2.
        f.receive(&[0b1100_0110]); // Reset Ctrl B: CB1
        assert_eq!(f.take_sent(), [0b1101_0101]); // Set Ctrl B: CB2
    }

    /// Records whether every `send_bytes` call succeeded.
    struct CheckingTransport {
        inner: Box<dyn Transport>,
        failures: Arc<Mutex<u32>>,
    }

    impl Transport for CheckingTransport {
        fn send(&mut self, byte: u8) {
            self.inner.send(byte);
        }

        fn send_bytes(&mut self, bytes: &[u8]) -> bool {
            let sent = self.inner.send_bytes(bytes);
            if !sent {
                *self.failures.lock().unwrap() += 1;
            }
            sent
        }

        fn is_connected(&self) -> bool {
            self.inner.is_connected()
        }

        fn shutdown(&mut self) {
            self.inner.shutdown();
        }
    }

    #[tokio::test]
    async fn exclusive_state_dump_and_shift_out_fit_the_pipe_ring() {
        let (transport, _pipe_relay) = crate::transport::PipeTransport::spawn(
            &["cat".to_string()],
            crate::TransportReporter::pending(None),
            |_| {},
        )
        .await
        .unwrap();
        let failures = Arc::new(Mutex::new(0));
        let (tx, rx) = unbounded();
        let mut via = Via6522::new(DEVICE_NAME).with_address(0xC000);
        via.attach_exclusive_transport(
            Box::new(CheckingTransport {
                inner: Box::new(transport),
                failures: Arc::clone(&failures),
            }),
            ChannelRelay::spawn(rx, 256),
        );
        via.write(ACR, ACR_OUT_PHI2);
        tx.send(HELLO).unwrap();
        wait_until(
            || matches!(&via.peer, Peer::Exclusive(peer) if !peer.relay.is_empty()),
            "relay did not buffer Hello in time",
        );
        via.tick(1); // the state dump
        via.write(SR, 0x55); // a Shift Out straight after it
        assert!(matches!(&via.peer, Peer::Exclusive(peer) if peer.in_session));
        assert_eq!(*failures.lock().unwrap(), 0);
        via.shutdown();
    }
}
