use std::collections::VecDeque;
use std::io;
use std::time::Duration;

use eframe::egui;
use tokio::io::{AsyncReadExt, AsyncWriteExt, WriteHalf};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_serial::{
    ClearBuffer, SerialPort, SerialPortBuilderExt, SerialPortInfo, SerialPortType, SerialStream,
    UsbPortInfo, available_ports,
};

const MAX_LOG_LINES: usize = 200;
const EEPROM_SIZE: usize = 128;
const PROFILE_COUNT: usize = 2;
const OUTPUTS_PER_PROFILE: usize = 3;
const CH55XDUINO_VID: u16 = 0x1209;
const CH55XDUINO_PID: u16 = 0xc550;
const OCXO_OFFSET: usize = 3;
const EEPROM_BLOCK_START: usize = 7;
const EEPROM_BLOCK_SIZE: usize = 47;
const MULTIPLIER_OFFSET: usize = 0;
const OUTPUTS_OFFSET: usize = 31;

#[derive(Clone, Debug, Default)]
pub struct PortSummary {
    pub port_name: String,
    pub summary: String,
    pub is_default_device: bool,
}

#[derive(Clone, Debug)]
pub struct SerialSnapshot {
    pub connection_status: String,
    pub ports: Vec<PortSummary>,
    pub connected_port: Option<String>,
    pub connected_usb_summary: Option<String>,
    pub tx_lines: u64,
    pub rx_lines: u64,
    pub last_event: String,
    pub last_error: Option<String>,
    pub log_lines: Vec<String>,
    pub port_scan_generation: u64,
    pub readback_generation: u64,
    pub readback_active_profile: Option<u8>,
    pub readback_ocxo_hz: Option<u32>,
    pub readback_output_hz: Option<[[u32; OUTPUTS_PER_PROFILE]; PROFILE_COUNT]>,
    pub readback_multiplier: Option<[u16; PROFILE_COUNT]>,
}

impl Default for SerialSnapshot {
    fn default() -> Self {
        Self {
            connection_status: "idle".to_owned(),
            ports: Vec::new(),
            connected_port: None,
            connected_usb_summary: None,
            tx_lines: 0,
            rx_lines: 0,
            last_event: "serial controller starting".to_owned(),
            last_error: None,
            log_lines: vec!["[system] serial controller started".to_owned()],
            port_scan_generation: 0,
            readback_generation: 0,
            readback_active_profile: None,
            readback_ocxo_hz: None,
            readback_output_hz: None,
            readback_multiplier: None,
        }
    }
}

pub struct SerialController {
    command_tx: mpsc::UnboundedSender<ControllerCommand>,
    snapshot_rx: watch::Receiver<SerialSnapshot>,
}

impl SerialController {
    pub fn spawn(runtime: &Runtime, repaint_ctx: egui::Context) -> Self {
        let initial = SerialSnapshot::default();
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (snapshot_tx, snapshot_rx) = watch::channel(initial.clone());

        runtime.spawn(controller_task(command_rx, snapshot_tx, repaint_ctx));

        Self {
            command_tx,
            snapshot_rx,
        }
    }

    pub fn snapshot(&self) -> SerialSnapshot {
        self.snapshot_rx.borrow().clone()
    }

    pub fn try_snapshot(&mut self) -> Option<SerialSnapshot> {
        match self.snapshot_rx.has_changed() {
            Ok(true) => Some(self.snapshot_rx.borrow_and_update().clone()),
            Ok(false) => None,
            Err(_) => {
                let mut snapshot = self.snapshot_rx.borrow().clone();
                snapshot.connection_status = "controller stopped".to_owned();
                snapshot.last_error = Some("serial state channel closed".to_owned());
                Some(snapshot)
            }
        }
    }

    pub fn refresh_ports(&self) {
        let _ = self.command_tx.send(ControllerCommand::RefreshPorts);
    }

    pub fn connect(&self, port_name: String, baud_rate: u32) {
        let _ = self.command_tx.send(ControllerCommand::Connect {
            port_name,
            baud_rate,
        });
    }

    pub fn disconnect(&self) {
        let _ = self.command_tx.send(ControllerCommand::Disconnect);
    }

    pub fn send_line(&self, line: String) {
        let _ = self.command_tx.send(ControllerCommand::SendLine(line));
    }
}

#[derive(Debug)]
enum ControllerCommand {
    RefreshPorts,
    Connect { port_name: String, baud_rate: u32 },
    Disconnect,
    SendLine(String),
}

#[derive(Debug)]
enum ReaderEvent {
    Line(String),
    Error(String),
}

#[derive(Default)]
struct DumpCollector {
    active: bool,
    bytes: Vec<u8>,
}

async fn controller_task(
    mut command_rx: mpsc::UnboundedReceiver<ControllerCommand>,
    snapshot_tx: watch::Sender<SerialSnapshot>,
    repaint_ctx: egui::Context,
) {
    let mut snapshot = SerialSnapshot::default();
    let (reader_event_tx, mut reader_event_rx) = mpsc::unbounded_channel();
    let mut writer: Option<WriteHalf<SerialStream>> = None;
    let mut reader_task: Option<JoinHandle<()>> = None;
    let mut dump_collector = DumpCollector::default();

    refresh_ports(&mut snapshot);
    publish(&snapshot_tx, &repaint_ctx, &snapshot);

    loop {
        tokio::select! {
            Some(command) = command_rx.recv() => {
                match command {
                    ControllerCommand::RefreshPorts => {
                        refresh_ports(&mut snapshot);
                    }
                    ControllerCommand::Connect { port_name, baud_rate } => {
                        disconnect_active_connection(&mut writer, &mut reader_task, &mut snapshot, false);
                        connect_port(
                            &port_name,
                            baud_rate,
                            &reader_event_tx,
                            &mut writer,
                            &mut reader_task,
                            &mut snapshot,
                        );
                    }
                    ControllerCommand::Disconnect => {
                        disconnect_active_connection(&mut writer, &mut reader_task, &mut snapshot, true);
                    }
                    ControllerCommand::SendLine(line) => {
                        send_line(&line, &mut writer, &mut reader_task, &mut snapshot).await;
                    }
                }

                publish(&snapshot_tx, &repaint_ctx, &snapshot);
            }
            Some(event) = reader_event_rx.recv() => {
                match event {
                    ReaderEvent::Line(line) => {
                        snapshot.rx_lines += 1;
                        snapshot.last_error = None;
                        snapshot.last_event = format!("received line {}", snapshot.rx_lines);
                        process_dump_line(&line, &mut dump_collector, &mut snapshot);
                        push_log(&mut snapshot, format!("< {line}"));
                    }
                    ReaderEvent::Error(error) => {
                        writer = None;
                        reader_task = None;
                        snapshot.connection_status = "error".to_owned();
                        snapshot.connected_port = None;
                        snapshot.connected_usb_summary = None;
                        snapshot.last_error = Some(error.clone());
                        snapshot.last_event = "reader task failed".to_owned();
                        push_log(&mut snapshot, format!("[error] {error}"));
                    }
                }

                publish(&snapshot_tx, &repaint_ctx, &snapshot);
            }
            else => break,
        }
    }
}

fn process_dump_line(
    line: &str,
    dump_collector: &mut DumpCollector,
    snapshot: &mut SerialSnapshot,
) {
    let trimmed = line.trim();

    if trimmed == "DataFlash dump:" {
        dump_collector.active = true;
        dump_collector.bytes.clear();
        snapshot.last_error = None;
        snapshot.last_event = "reading dataflash dump".to_owned();
        return;
    }

    if !dump_collector.active {
        return;
    }

    if trimmed == "Done." {
        let result = parse_device_dump(&dump_collector.bytes);
        dump_collector.active = false;
        dump_collector.bytes.clear();

        match result {
            Ok((active_profile, ocxo_hz, output_hz, multiplier)) => {
                snapshot.readback_generation += 1;
                snapshot.readback_active_profile = Some(active_profile);
                snapshot.readback_ocxo_hz = Some(ocxo_hz);
                snapshot.readback_output_hz = Some(output_hz);
                snapshot.readback_multiplier = Some(multiplier);
                snapshot.last_error = None;
                snapshot.last_event = "read frequencies from device".to_owned();
            }
            Err(error) => {
                snapshot.last_error = Some(error);
                snapshot.last_event = "failed to parse dataflash dump".to_owned();
            }
        }

        return;
    }

    if let Err(error) = parse_dump_hex_line(trimmed, &mut dump_collector.bytes) {
        dump_collector.active = false;
        dump_collector.bytes.clear();
        snapshot.last_error = Some(error);
        snapshot.last_event = "failed to parse dataflash dump".to_owned();
    }
}

fn parse_dump_hex_line(line: &str, bytes: &mut Vec<u8>) -> Result<(), String> {
    for token in line.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }

        let byte = u8::from_str_radix(token, 16)
            .map_err(|_| format!("invalid dump byte `{token}` in device response"))?;
        bytes.push(byte);
    }

    Ok(())
}

fn parse_device_dump(
    bytes: &[u8],
) -> Result<
    (
        u8,
        u32,
        [[u32; OUTPUTS_PER_PROFILE]; PROFILE_COUNT],
        [u16; PROFILE_COUNT],
    ),
    String,
> {
    if bytes.len() != EEPROM_SIZE {
        return Err(format!(
            "expected {EEPROM_SIZE} bytes in dataflash dump, got {}",
            bytes.len()
        ));
    }

    let active_profile = match bytes[2] {
        1 | 2 => bytes[2],
        other => {
            return Err(format!(
                "device reported invalid active profile value `{other}` in dataflash"
            ));
        }
    };

    let ocxo_hz = u32::from_be_bytes([
        bytes[OCXO_OFFSET],
        bytes[OCXO_OFFSET + 1],
        bytes[OCXO_OFFSET + 2],
        bytes[OCXO_OFFSET + 3],
    ]);

    let mut output_hz = [[0_u32; OUTPUTS_PER_PROFILE]; PROFILE_COUNT];
    let mut multiplier = [0_u16; PROFILE_COUNT];

    for (profile_index, profile_outputs) in output_hz.iter_mut().enumerate() {
        let profile_base = EEPROM_BLOCK_START + profile_index * EEPROM_BLOCK_SIZE;
        let base = profile_base + OUTPUTS_OFFSET;
        multiplier[profile_index] = (((bytes[profile_base + MULTIPLIER_OFFSET] as u16) << 4)
            | ((bytes[profile_base + MULTIPLIER_OFFSET + 1] as u16) >> 4))
            as u16;

        for (output_index, frequency_hz) in profile_outputs.iter_mut().enumerate() {
            let offset = base + output_index * 4;
            *frequency_hz = u32::from_be_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ]);
        }
    }

    Ok((active_profile, ocxo_hz, output_hz, multiplier))
}

fn refresh_ports(snapshot: &mut SerialSnapshot) {
    match available_ports() {
        Ok(ports) => {
            snapshot.ports = ports.into_iter().map(port_summary).collect();
            snapshot.port_scan_generation += 1;
            snapshot.last_error = None;
            snapshot.last_event = format!("discovered {} serial port(s)", snapshot.ports.len());
            if snapshot.connected_port.is_none() {
                snapshot.connection_status = "ports refreshed".to_owned();
            }
        }
        Err(error) => {
            snapshot.last_error = Some(format!("failed to enumerate serial ports: {error}"));
            snapshot.last_event = "serial port enumeration failed".to_owned();
            snapshot.connection_status = "enumeration error".to_owned();
            push_log(
                snapshot,
                format!("[error] failed to enumerate serial ports: {error}"),
            );
        }
    }
}

fn connect_port(
    port_name: &str,
    baud_rate: u32,
    reader_event_tx: &mpsc::UnboundedSender<ReaderEvent>,
    writer: &mut Option<WriteHalf<SerialStream>>,
    reader_task: &mut Option<JoinHandle<()>>,
    snapshot: &mut SerialSnapshot,
) {
    let builder = tokio_serial::new(port_name, baud_rate).dtr_on_open(true);

    match builder.open_native_async() {
        Ok(stream) => {
            let usb_summary = snapshot
                .ports
                .iter()
                .find(|port| port.port_name == port_name)
                .map(|port| port.summary.clone())
                .filter(|summary| !summary.is_empty());

            #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
            let mut stream = stream;

            #[cfg(target_os = "windows")]
            {
                if let Err(error) = stream.write_data_terminal_ready(true) {
                    push_log(
                        snapshot,
                        format!("[warning] failed to assert DTR on {port_name}: {error}"),
                    );
                }

                if let Err(error) = stream.write_request_to_send(true) {
                    push_log(
                        snapshot,
                        format!("[warning] failed to assert RTS on {port_name}: {error}"),
                    );
                }
            }

            if let Err(error) = stream.clear(ClearBuffer::All) {
                push_log(
                    snapshot,
                    format!("[warning] failed to clear serial buffers on {port_name}: {error}"),
                );
            }

            let (reader, write_half) = tokio::io::split(stream);
            let event_tx = reader_event_tx.clone();
            let port_name_owned = port_name.to_owned();

            *writer = Some(write_half);
            *reader_task = Some(tokio::spawn(async move {
                read_lines_task(port_name_owned, reader, event_tx).await;
            }));

            snapshot.connection_status = "connected".to_owned();
            snapshot.connected_port = Some(port_name.to_owned());
            snapshot.connected_usb_summary = usb_summary;
            snapshot.last_error = None;
            snapshot.last_event = format!("connected to {port_name} at {baud_rate} baud");
            push_log(
                snapshot,
                format!("[system] connected to {port_name} at {baud_rate} baud"),
            );
        }
        Err(error) => {
            snapshot.connection_status = "connect error".to_owned();
            snapshot.connected_port = None;
            snapshot.connected_usb_summary = None;
            snapshot.last_error = Some(format!("failed to open {port_name}: {error}"));
            snapshot.last_event = format!("failed to connect to {port_name}");
            push_log(
                snapshot,
                format!("[error] failed to open {port_name}: {error}"),
            );
        }
    }
}

async fn send_line(
    line: &str,
    writer: &mut Option<WriteHalf<SerialStream>>,
    reader_task: &mut Option<JoinHandle<()>>,
    snapshot: &mut SerialSnapshot,
) {
    if writer.is_none() {
        snapshot.last_error = Some("no serial port connected".to_owned());
        snapshot.last_event = "send rejected".to_owned();
        return;
    }

    let mut payload = line.as_bytes().to_vec();
    payload.extend_from_slice(b"\r\n");

    let write_result = {
        let port = writer.as_mut().expect("serial writer checked above");
        match port.write_all(&payload).await {
            Ok(()) => port.flush().await,
            Err(error) => Err(error),
        }
    };

    match write_result {
        Ok(()) => {
            snapshot.tx_lines += 1;
            snapshot.last_error = None;
            snapshot.last_event = format!("sent line {}", snapshot.tx_lines);
            push_log(snapshot, format!("> {line}"));
        }
        Err(error) => {
            handle_writer_error(error, writer, reader_task, snapshot);
        }
    }
}

fn handle_writer_error(
    error: io::Error,
    writer: &mut Option<WriteHalf<SerialStream>>,
    reader_task: &mut Option<JoinHandle<()>>,
    snapshot: &mut SerialSnapshot,
) {
    *writer = None;
    if let Some(task) = reader_task.take() {
        task.abort();
    }

    snapshot.connection_status = "write error".to_owned();
    snapshot.connected_port = None;
    snapshot.connected_usb_summary = None;
    snapshot.last_error = Some(format!("serial write failed: {error}"));
    snapshot.last_event = "disconnected after write failure".to_owned();
    push_log(snapshot, format!("[error] serial write failed: {error}"));
}

fn disconnect_active_connection(
    writer: &mut Option<WriteHalf<SerialStream>>,
    reader_task: &mut Option<JoinHandle<()>>,
    snapshot: &mut SerialSnapshot,
    explicit: bool,
) {
    *writer = None;
    if let Some(task) = reader_task.take() {
        task.abort();
    }

    if explicit || snapshot.connected_port.is_some() {
        snapshot.connection_status = "disconnected".to_owned();
        snapshot.connected_port = None;
        snapshot.connected_usb_summary = None;
        snapshot.last_event = if explicit {
            "serial port disconnected by user".to_owned()
        } else {
            "serial port disconnected".to_owned()
        };
        snapshot.last_error = None;
        let message = snapshot.last_event.clone();
        push_log(snapshot, format!("[system] {message}"));
    }
}

async fn read_lines_task(
    port_name: String,
    mut reader: tokio::io::ReadHalf<SerialStream>,
    event_tx: mpsc::UnboundedSender<ReaderEvent>,
) {
    let mut read_buffer = [0_u8; 512];
    let mut line_buffer = Vec::with_capacity(256);

    loop {
        match reader.read(&mut read_buffer).await {
            Ok(0) => {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            Ok(bytes_read) => {
                for &byte in &read_buffer[..bytes_read] {
                    if matches!(byte, b'\r' | b'\n') {
                        if !line_buffer.is_empty() {
                            let line = String::from_utf8_lossy(&line_buffer).into_owned();
                            let _ = event_tx.send(ReaderEvent::Line(line));
                            line_buffer.clear();
                        }
                    } else {
                        line_buffer.push(byte);
                    }
                }
            }
            Err(error) => {
                #[cfg(target_os = "windows")]
                if error.raw_os_error() == Some(995) {
                    // Windows overlapped COM reads can surface ERROR_OPERATION_ABORTED
                    // transiently; retry instead of dropping the connection.
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }

                let _ = event_tx.send(ReaderEvent::Error(format!(
                    "serial read failed on {port_name}: {error}"
                )));
                break;
            }
        }
    }
}

fn publish(
    snapshot_tx: &watch::Sender<SerialSnapshot>,
    repaint_ctx: &egui::Context,
    snapshot: &SerialSnapshot,
) {
    let _ = snapshot_tx.send(snapshot.clone());
    repaint_ctx.request_repaint();
}

fn port_summary(port: SerialPortInfo) -> PortSummary {
    let is_default_device = is_default_device(&port.port_type);
    let summary = match &port.port_type {
        SerialPortType::UsbPort(info) => format_usb_summary(&info),
        SerialPortType::PciPort => "pci".to_owned(),
        SerialPortType::BluetoothPort => "bluetooth".to_owned(),
        SerialPortType::Unknown => "unknown".to_owned(),
    };

    PortSummary {
        port_name: port.port_name,
        summary,
        is_default_device,
    }
}

fn is_default_device(port_type: &SerialPortType) -> bool {
    match port_type {
        SerialPortType::UsbPort(info) => info.vid == CH55XDUINO_VID && info.pid == CH55XDUINO_PID,
        _ => false,
    }
}

fn format_usb_summary(info: &UsbPortInfo) -> String {
    let mut parts = Vec::new();

    if let Some(product) = &info.product {
        parts.push(product.clone());
    }

    if let Some(manufacturer) = &info.manufacturer {
        parts.push(manufacturer.clone());
    }

    parts.push(format!("VID:{:04x} PID:{:04x}", info.vid, info.pid));

    if let Some(serial_number) = &info.serial_number {
        parts.push(format!("SN:{serial_number}"));
    }

    parts.join(" | ")
}

fn push_log(snapshot: &mut SerialSnapshot, line: String) {
    let mut log = VecDeque::from(std::mem::take(&mut snapshot.log_lines));
    log.push_back(line);
    while log.len() > MAX_LOG_LINES {
        log.pop_front();
    }
    snapshot.log_lines = log.into();
}
