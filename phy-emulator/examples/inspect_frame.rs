use phy_emulator::frame_codec::CanLogicalFrame;

fn main() {
    let frame = CanLogicalFrame {
        id: 0x100, // Exemplo de ID de controle do veículo
        rtr: false,
        dlc: 4,
        data: [0x00, 0xFF, 0x12, 0x34, 0, 0, 0, 0],
    };

    let bitstream = frame.to_physical_bitstream();
    let bit_string: String = bitstream.iter().map(|b| char::from(b'0' + *b)).collect();

    println!("=== Inspeção de Quadro CAN Físico (ISO 11898-1) ===");
    println!("ID: 0x{:03X} | DLC: {} | Payload: {:02X?}", frame.id, frame.dlc, &frame.data[..frame.dlc as usize]);
    println!("Total de bits no barramento (com stuffing): {} bits", bitstream.len());
    println!("Duração a 500 kbps: {:.2} µs", (bitstream.len() as f64) * 2.0);
    println!("Bitstream completo:\n{}", bit_string);

    let decoded = CanLogicalFrame::from_physical_bitstream(&bitstream).unwrap();
    println!("Decodificação validada com sucesso: ID 0x{:03X}", decoded.id);
}
