use system_theme::ThemeColor;

/// 将 ThemeColor 转换为 u32（0xRRGGBB），与 `MainConfig.accent_color` 的存储形态一致
pub fn theme_color_to_u32(color: ThemeColor) -> u32 {
    let r = (color.red.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (color.green.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (color.blue.clamp(0.0, 1.0) * 255.0).round() as u32;

    (r << 16) | (g << 8) | b
}

/// 将 ThemeColor 转换为带 # 号的十六进制字符串 (例如: "#4A92CB")
pub fn theme_color_to_hex(color: ThemeColor) -> String {
    format!("#{:06X}", theme_color_to_u32(color))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_u32_are_consistent() {
        let color = ThemeColor::from_rgb8(0x4A, 0x92, 0xCB);
        assert_eq!(theme_color_to_u32(color), 0x4a92cb);
        assert_eq!(theme_color_to_hex(color), "#4A92CB");
    }

    #[test]
    fn clamps_out_of_range_components() {
        let color = ThemeColor {
            red: 2.0,
            green: -1.0,
            blue: 0.5,
        };
        assert_eq!(theme_color_to_u32(color), 0xff0080);
    }
}
