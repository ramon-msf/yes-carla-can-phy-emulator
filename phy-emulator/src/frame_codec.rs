#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanLogicalFrame {
    pub id: u16,          // Standard 11-bit ID (0x000 a 0x7FF)
    pub rtr: bool,        // Remote Transmission Request
    pub dlc: u8,          // Data Length Code (0 a 8)
    pub data: [u8; 8],    // Payload
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameDecodeError {
    InvalidSof,
    BitStuffingViolation { bit_index: usize },
    CrcMismatch { expected: u16, received: u16 },
    InvalidDelimiter,
    UnexpectedEndOfFrame,
}

/// Calcula o CRC-15 conforme ISO 11898-1 (Polinômio: x^15 + x^14 + x^10 + x^8 + x^7 + x^4 + x^3 + 1 -> 0x4599)
pub fn compute_crc15(bits: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &bit in bits {
        let crc_next = ((bit as u16) ^ ((crc >> 14) & 1)) & 1;
        crc = (crc << 1) & 0x7FFF;
        if crc_next != 0 {
            crc ^= 0x4599;
        }
    }
    crc
}

/// Aplica Bit Stuffing: após 5 bits consecutivos de mesmo valor, insere 1 bit oposto.
pub fn apply_bit_stuffing(raw_bits: &[u8]) -> Vec<u8> {
    let mut stuffed = Vec::with_capacity(raw_bits.len() + (raw_bits.len() / 5));
    let mut last_bit: u8 = 2; // Valor inválido inicial
    let mut consecutive_count: u8 = 0;

    for &bit in raw_bits {
        stuffed.push(bit);
        if bit == last_bit {
            consecutive_count += 1;
            if consecutive_count == 5 {
                let stuff_bit = if bit == 0 { 1 } else { 0 };
                stuffed.push(stuff_bit);
                last_bit = stuff_bit;
                consecutive_count = 1;
            }
        } else {
            last_bit = bit;
            consecutive_count = 1;
        }
    }
    stuffed
}

/// Remove Bit Stuffing e valida violações (6 bits consecutivos iguais = Stuff Error)
pub fn remove_bit_stuffing(stuffed_bits: &[u8], expected_unstuffed_len: usize) -> Result<(Vec<u8>, usize), FrameDecodeError> {
    let mut unstuffed = Vec::with_capacity(expected_unstuffed_len);
    let mut last_bit: u8 = 2;
    let mut consecutive_count: u8 = 0;
    let mut expect_stuff_bit = false;
    let mut consumed_bits = 0;

    for (idx, &bit) in stuffed_bits.iter().enumerate() {
        consumed_bits = idx + 1;

        if expect_stuff_bit {
            // O bit atual DEVE ser o oposto do anterior
            if bit == last_bit {
                return Err(FrameDecodeError::BitStuffingViolation { bit_index: idx });
            }
            expect_stuff_bit = false;
            last_bit = bit;
            consecutive_count = 1;
            continue;
        }

        unstuffed.push(bit);

        if bit == last_bit {
            consecutive_count += 1;
            if consecutive_count == 5 {
                expect_stuff_bit = true;
            }
        } else {
            last_bit = bit;
            consecutive_count = 1;
        }

        if unstuffed.len() == expected_unstuffed_len {
            break;
        }
    }

    if unstuffed.len() < expected_unstuffed_len {
        return Err(FrameDecodeError::UnexpectedEndOfFrame);
    }

    Ok((unstuffed, consumed_bits))
}

impl CanLogicalFrame {
    /// Serializa o quadro lógico em um bitstream físico completo (SOF até EOF)
    pub fn to_physical_bitstream(&self) -> Vec<u8> {
        let dlc_clamped = self.dlc.min(8);
        let mut pre_crc_bits = Vec::with_capacity(19 + (dlc_clamped as usize * 8));

        // 1. SOF (Start of Frame) = 0 (Dominante)
        pre_crc_bits.push(0);

        // 2. Arbitration Field: 11-bit ID (MSB primeiro) + RTR
        for i in (0..11).rev() {
            pre_crc_bits.push(((self.id >> i) & 1) as u8);
        }
        pre_crc_bits.push(if self.rtr { 1 } else { 0 });

        // 3. Control Field: IDE (0 = Standard) + r0 (0) + DLC (4 bits)
        pre_crc_bits.push(0); // IDE
        pre_crc_bits.push(0); // r0
        for i in (0..4).rev() {
            pre_crc_bits.push((dlc_clamped >> i) & 1);
        }

        // 4. Data Field (se não for RTR)
        if !self.rtr {
            for byte_idx in 0..(dlc_clamped as usize) {
                let byte = self.data[byte_idx];
                for bit_idx in (0..8).rev() {
                    pre_crc_bits.push((byte >> bit_idx) & 1);
                }
            }
        }

        // 5. Cálculo do CRC-15 sobre SOF + Arbitration + Control + Data
        let crc = compute_crc15(&pre_crc_bits);
        let mut stuffable_region = pre_crc_bits;
        for i in (0..15).rev() {
            stuffable_region.push(((crc >> i) & 1) as u8);
        }

        // 6. Aplicação de Bit Stuffing (SOF até o final do CRC)
        let mut physical_frame = apply_bit_stuffing(&stuffable_region);

        // 7. Campos Fixos (Sem Bit Stuffing):
        physical_frame.push(1); // CRC Delimiter (Recessivo)
        physical_frame.push(1); // ACK Slot (Transmissor envia 1; receptor força 0 no barramento)
        physical_frame.push(1); // ACK Delimiter (Recessivo)

        // 8. EOF (End of Frame): 7 bits recessivos
        for _ in 0..7 {
            physical_frame.push(1);
        }

        physical_frame
    }

    /// Desserializa e valida um bitstream físico capturado do barramento
    pub fn from_physical_bitstream(bitstream: &[u8]) -> Result<Self, FrameDecodeError> {
        if bitstream.is_empty() || bitstream[0] != 0 {
            return Err(FrameDecodeError::InvalidSof);
        }

        // Cabeçalho mínimo sem stuffing: SOF(1) + ID(11) + RTR(1) + IDE(1) + r0(1) + DLC(4) = 19 bits
        let (header_bits, _) = remove_bit_stuffing(bitstream, 19)?;

        let mut id: u16 = 0;
        for i in 0..11 {
            id = (id << 1) | (header_bits[1 + i] as u16);
        }
        let rtr = header_bits[12] == 1;

        let mut dlc: u8 = 0;
        for i in 0..4 {
            dlc = (dlc << 1) | header_bits[15 + i];
        }
        let payload_bytes = if rtr { 0 } else { dlc.min(8) as usize };

        // Tamanho total com stuffing: 19 (header) + payload_bytes*8 + 15 (CRC)
        let total_unstuffed_len = 19 + (payload_bytes * 8) + 15;
        let (unstuffed, consumed) = remove_bit_stuffing(bitstream, total_unstuffed_len)?;

        // Extrai payload
        let mut data = [0u8; 8];
        for b in 0..payload_bytes {
            let mut byte_val: u8 = 0;
            for bit in 0..8 {
                byte_val = (byte_val << 1) | unstuffed[19 + (b * 8) + bit];
            }
            data[b] = byte_val;
        }

        // Extrai e valida CRC-15
        let crc_start = 19 + (payload_bytes * 8);
        let mut received_crc: u16 = 0;
        for i in 0..15 {
            received_crc = (received_crc << 1) | (unstuffed[crc_start + i] as u16);
        }
        let expected_crc = compute_crc15(&unstuffed[..crc_start]);

        if received_crc != expected_crc {
            return Err(FrameDecodeError::CrcMismatch {
                expected: expected_crc,
                received: received_crc,
            });
        }

        // Valida CRC Delimiter, ACK Delimiter e EOF (precisa de pelo menos 10 bits após consumed)
        if bitstream.len() < consumed + 10 {
            return Err(FrameDecodeError::UnexpectedEndOfFrame);
        }
        if bitstream[consumed] != 1 || bitstream[consumed + 2] != 1 {
            return Err(FrameDecodeError::InvalidDelimiter);
        }

        Ok(CanLogicalFrame { id, rtr, dlc, data })
    }
}
