use phy_emulator::frame_codec::{apply_bit_stuffing, compute_crc15};
use phy_emulator::socketcan_raw::{RawCanSocket, CAN_ERR_FLAG};
use std::env;
use std::thread;
use std::time::Duration;

fn bits_to_str(bits: &[u8]) -> String {
    bits.iter().map(|b| if *b == 0 { '0' } else { '1' }).collect()
}

fn analyze_and_print(id: u16, data: &[u8], bitrate: u64) {
    let mut payload = [0u8; 8];
    let dlc = data.len().min(8);
    payload[..dlc].copy_from_slice(&data[..dlc]);

    let mut raw_bits: Vec<u8> = Vec::new();
    raw_bits.push(0); // SOF
    for i in (0..11).rev() {
        raw_bits.push(((id >> i) & 1) as u8);
    }
    raw_bits.extend_from_slice(&[0, 0, 0]); // RTR, IDE, r0
    for i in (0..4).rev() {
        raw_bits.push(((dlc as u8 >> i) & 1) as u8);
    }
    for byte in &payload[..dlc] {
        for i in (0..8).rev() {
            raw_bits.push((byte >> i) & 1);
        }
    }

    let crc = compute_crc15(&raw_bits);
    for i in (0..15).rev() {
        raw_bits.push(((crc >> i) & 1) as u8);
    }

    let mut stuffed_bits = apply_bit_stuffing(&raw_bits);
    let fixed_tail_start = stuffed_bits.len();
    let fixed_tail = [1u8, 0, 1, 1, 1, 1, 1, 1, 1, 1];
    stuffed_bits.extend_from_slice(&fixed_tail);

    let mut annotated_stuffed = String::new();
    let mut run_val = 2u8;
    let mut run_len = 0usize;
    let mut stuff_positions = Vec::new();

    for (idx, &b) in stuffed_bits.iter().enumerate() {
        if idx < fixed_tail_start && run_len == 5 {
            annotated_stuffed.push_str(&format!("[{}]", b));
            stuff_positions.push((idx, b));
            run_val = b;
            run_len = 1;
        } else {
            annotated_stuffed.push(if b == 0 { '0' } else { '1' });
            if b == run_val {
                run_len += 1;
            } else {
                run_val = b;
                run_len = 1;
            }
        }
    }

    let data_end = 19 + (dlc * 8);
    let crc_end = data_end + 15;
    let bit_time_us = 1_000_000.0 / bitrate as f64;
    let total_time_us = stuffed_bits.len() as f64 * bit_time_us;

    println!("=========================================================================");
    println!(" ANATOMIA FÍSICA DO QUADRO CAN (ISO 11898-1) — CAMADA DE ENLACE/FÍSICA");
    println!("=========================================================================");
    println!(
        "Quadro SocketCAN (Alto Nível): ID = 0x{:03X} | DLC = {} | Data = {:02X?}",
        id,
        dlc,
        &payload[..dlc]
    );
    println!("Bitrate: {} bps ({:.2} µs/bit)\n", bitrate, bit_time_us);

    println!("1. CAMPOS LÓGICOS (ANTES DO BIT STUFFING — {} bits):", raw_bits.len() + 10);
    println!("   [SOF]            : {}", bits_to_str(&raw_bits[0..1]));
    println!("   [ID (11 bits)]   : {} (0x{:03X})", bits_to_str(&raw_bits[1..12]), id);
    println!("   [RTR|IDE|r0]     : {}", bits_to_str(&raw_bits[12..15]));
    println!("   [DLC (4 bits)]   : {} ({} bytes)", bits_to_str(&raw_bits[15..19]), dlc);
    println!("   [DATA ({:2} bits)]  : {}", dlc * 8, bits_to_str(&raw_bits[19..data_end]));
    println!("   [CRC-15]         : {} (0x{:04X})", bits_to_str(&raw_bits[data_end..crc_end]), crc);
    println!(
        "   [CRC_DEL|ACK|EOF]: {} (10 bits fixos sem stuffing)\n",
        bits_to_str(&fixed_tail)
    );

    println!("2. BITSTREAM REAL NO FIO (COM BIT STUFFING — {} bits totais):", stuffed_bits.len());
    println!("   {}\n", annotated_stuffed);

    println!("3. MÉTRICAS FÍSICAS DO QUADRO:");
    println!("   • Stuff bits inseridos : {} bit(s) -> {:?}", stuff_positions.len(), stuff_positions);
    println!(
        "   • Overhead de stuffing : +{:.1}% ({} -> {} bits)",
        (stuff_positions.len() as f64 / (raw_bits.len() + 10) as f64) * 100.0,
        raw_bits.len() + 10,
        stuffed_bits.len()
    );
    println!("   • Duração no barramento: {:.2} µs\n", total_time_us);
}

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() >= 2 && args[1] == "--live" {
        let iface = args.get(2).map(|s| s.as_str()).unwrap_or("vcan0");
        let filter_id = args.get(3).and_then(|s| {
            let clean = s.trim_start_matches("0x").trim_start_matches("0X");
            u16::from_str_radix(clean, 16).ok()
        });

        let sock = RawCanSocket::open(iface)
            .unwrap_or_else(|e| panic!("Erro ao abrir {}: {}", iface, e));

        println!("=== Inspetor Físico ao Vivo em {} (Ctrl+C para sair) ===", iface);
        if let Some(fid) = filter_id {
            println!("Filtro ativo: apenas ID 0x{:03X}\n", fid);
        }

        loop {
            while let Ok(Some(raw)) = sock.try_read() {
                if (raw.can_id & CAN_ERR_FLAG) != 0 || raw.can_id == 0x7FE {
                    continue;
                }
                let id = (raw.can_id & 0x7FF) as u16;
                if let Some(fid) = filter_id {
                    if id != fid {
                        continue;
                    }
                }
                let dlc = (raw.can_dlc as usize).min(8);
                analyze_and_print(id, &raw.data[..dlc], 500_000);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    if args.len() < 2 {
        analyze_and_print(0x600, &[0x80, 0x00, 0x00, 0x00], 500_000);
        return;
    }

    let id_str = args[1].trim_start_matches("0x").trim_start_matches("0X");
    let id = u16::from_str_radix(id_str, 16).unwrap_or(0x600);
    let data: Vec<u8> = args
        .iter()
        .skip(2)
        .filter_map(|s| u8::from_str_radix(s, 16).ok())
        .collect();

    analyze_and_print(id, &data, 500_000);
}
