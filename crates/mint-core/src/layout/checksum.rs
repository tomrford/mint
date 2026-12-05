use super::settings::ChecksumConfig;

/// Computes CRC-32 with configurable polynomial, initial value, reflection, and XOR-out.
pub fn calculate_crc(data: &[u8], crc_settings: &ChecksumConfig) -> u32 {
    let ref_in = crc_settings.ref_in;
    let mut crc = if ref_in {
        crc_settings.start.reverse_bits()
    } else {
        crc_settings.start
    };
    let poly = if ref_in {
        crc_settings.polynomial.reverse_bits()
    } else {
        crc_settings.polynomial
    };

    if !data.is_empty() {
        let mut table = [0u32; 256];
        for (index, slot) in table.iter_mut().enumerate() {
            let mut step = if ref_in {
                index as u32
            } else {
                (index as u32) << 24
            };
            if ref_in {
                for _ in 0..8 {
                    step = (step >> 1) ^ ((step & 1) * poly);
                }
            } else {
                for _ in 0..8 {
                    step = (step << 1) ^ (((step >> 31) & 1) * poly);
                }
            }
            *slot = step;
        }

        if ref_in {
            for &byte in data {
                crc = table[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
            }
        } else {
            for &byte in data {
                crc = table[(((crc >> 24) ^ u32::from(byte)) & 0xFF) as usize] ^ (crc << 8);
            }
        }
    }

    if ref_in ^ crc_settings.ref_out {
        crc = crc.reverse_bits();
    }

    crc ^ crc_settings.xor_out
}
