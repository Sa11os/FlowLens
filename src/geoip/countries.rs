//! ISO 3166-1 alpha-2 country/region metadata and local special-IP classification.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, Copy)]
pub struct CountryMeta {
    pub code: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct SpecialIp {
    pub code: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    pub detail_zh: &'static str,
}

/// Classify non-public / private / special-purpose IPv4 & IPv6 addresses offline.
pub fn classify_special(raw: IpAddr) -> Option<SpecialIp> {
    let ip = raw.to_canonical();
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

fn classify_v4(ip: Ipv4Addr) -> Option<SpecialIp> {
    let [a, b, c, _] = ip.octets();
    if ip.is_loopback() {
        return Some(SpecialIp {
            code: "LOCAL",
            zh: "本机",
            en: "Loopback",
            detail_zh: "本机回环地址",
        });
    }
    if ip.is_private() {
        return Some(SpecialIp {
            code: "LAN",
            zh: "内网",
            en: "LAN",
            detail_zh: "局域网私有地址",
        });
    }
    // RFC 2544 benchmarking range 198.18.0.0/15 — widely used as Fake-IP / TUN by Clash, Mihomo, VPNs.
    if a == 198 && (b == 18 || b == 19) {
        return Some(SpecialIp {
            code: "TUN",
            zh: "代理虚拟",
            en: "Proxy/TUN",
            detail_zh: "代理 Fake-IP / 虚拟网卡地址 (198.18.0.0/15)",
        });
    }
    // RFC 6598 Shared Address Space 100.64.0.0/10 (CGNAT / Tailscale)
    if a == 100 && (64..=127).contains(&b) {
        return Some(SpecialIp {
            code: "CGNAT",
            zh: "内网穿透",
            en: "CGNAT",
            detail_zh: "运营商共享内网 / 虚拟组网 (100.64.0.0/10)",
        });
    }
    if ip.is_link_local() {
        return Some(SpecialIp {
            code: "LINK",
            zh: "链路本地",
            en: "Link-Local",
            detail_zh: "链路本地地址 (169.254.0.0/16)",
        });
    }
    if ip.is_multicast() || ip.is_broadcast() {
        return Some(SpecialIp {
            code: "MULTI",
            zh: "组播/广播",
            en: "Multicast",
            detail_zh: "局域网组播或广播地址",
        });
    }
    if ip.is_unspecified()
        || a == 0
        || a >= 240
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
    {
        return Some(SpecialIp {
            code: "RES",
            zh: "保留地址",
            en: "Reserved",
            detail_zh: "IETF 保留或文档地址",
        });
    }
    None
}

fn classify_v6(ip: Ipv6Addr) -> Option<SpecialIp> {
    let segs = ip.segments();
    if ip.is_loopback() {
        return Some(SpecialIp {
            code: "LOCAL",
            zh: "本机",
            en: "Loopback",
            detail_zh: "IPv6 本机回环",
        });
    }
    if (segs[0] & 0xfe00) == 0xfc00 {
        return Some(SpecialIp {
            code: "LAN",
            zh: "内网",
            en: "LAN",
            detail_zh: "IPv6 唯一本地地址 (ULA)",
        });
    }
    if (segs[0] & 0xffc0) == 0xfe80 {
        return Some(SpecialIp {
            code: "LINK",
            zh: "链路本地",
            en: "Link-Local",
            detail_zh: "IPv6 链路本地地址",
        });
    }
    if ip.is_multicast() {
        return Some(SpecialIp {
            code: "MULTI",
            zh: "组播",
            en: "Multicast",
            detail_zh: "IPv6 组播地址",
        });
    }
    if ip.is_unspecified() || (segs[0] == 0x2001 && segs[1] == 0x0db8) {
        return Some(SpecialIp {
            code: "RES",
            zh: "保留地址",
            en: "Reserved",
            detail_zh: "IPv6 保留地址",
        });
    }
    None
}

pub fn lookup_country(code: &str) -> Option<&'static CountryMeta> {
    let upper = code.trim().to_ascii_uppercase();
    COUNTRIES
        .binary_search_by_key(&upper.as_str(), |c| c.code)
        .ok()
        .map(|i| &COUNTRIES[i])
}

/// Sorted by ISO 3166-1 alpha-2 code for binary search.
static COUNTRIES: &[CountryMeta] = &[
    CountryMeta {
        code: "AD",
        zh: "安道尔",
        en: "Andorra",
        lat: 42.55,
        lon: 1.60,
    },
    CountryMeta {
        code: "AE",
        zh: "阿联酋",
        en: "United Arab Emirates",
        lat: 23.42,
        lon: 53.85,
    },
    CountryMeta {
        code: "AF",
        zh: "阿富汗",
        en: "Afghanistan",
        lat: 33.94,
        lon: 67.71,
    },
    CountryMeta {
        code: "AG",
        zh: "安提瓜和巴布达",
        en: "Antigua & Barbuda",
        lat: 17.06,
        lon: -61.80,
    },
    CountryMeta {
        code: "AL",
        zh: "阿尔巴尼亚",
        en: "Albania",
        lat: 41.15,
        lon: 20.17,
    },
    CountryMeta {
        code: "AM",
        zh: "亚美尼亚",
        en: "Armenia",
        lat: 40.07,
        lon: 45.04,
    },
    CountryMeta {
        code: "AO",
        zh: "安哥拉",
        en: "Angola",
        lat: -11.20,
        lon: 17.87,
    },
    CountryMeta {
        code: "AR",
        zh: "阿根廷",
        en: "Argentina",
        lat: -38.42,
        lon: -63.62,
    },
    CountryMeta {
        code: "AT",
        zh: "奥地利",
        en: "Austria",
        lat: 47.52,
        lon: 14.55,
    },
    CountryMeta {
        code: "AU",
        zh: "澳大利亚",
        en: "Australia",
        lat: -25.27,
        lon: 133.78,
    },
    CountryMeta {
        code: "AZ",
        zh: "阿塞拜疆",
        en: "Azerbaijan",
        lat: 40.14,
        lon: 47.58,
    },
    CountryMeta {
        code: "BA",
        zh: "波黑",
        en: "Bosnia & Herzegovina",
        lat: 43.92,
        lon: 17.68,
    },
    CountryMeta {
        code: "BB",
        zh: "巴巴多斯",
        en: "Barbados",
        lat: 13.19,
        lon: -59.54,
    },
    CountryMeta {
        code: "BD",
        zh: "孟加拉国",
        en: "Bangladesh",
        lat: 23.68,
        lon: 90.36,
    },
    CountryMeta {
        code: "BE",
        zh: "比利时",
        en: "Belgium",
        lat: 50.50,
        lon: 4.47,
    },
    CountryMeta {
        code: "BF",
        zh: "布基纳法索",
        en: "Burkina Faso",
        lat: 12.24,
        lon: -1.56,
    },
    CountryMeta {
        code: "BG",
        zh: "保加利亚",
        en: "Bulgaria",
        lat: 42.73,
        lon: 25.49,
    },
    CountryMeta {
        code: "BH",
        zh: "巴林",
        en: "Bahrain",
        lat: 26.07,
        lon: 50.56,
    },
    CountryMeta {
        code: "BI",
        zh: "布隆迪",
        en: "Burundi",
        lat: -3.37,
        lon: 29.92,
    },
    CountryMeta {
        code: "BJ",
        zh: "贝宁",
        en: "Benin",
        lat: 9.31,
        lon: 2.32,
    },
    CountryMeta {
        code: "BM",
        zh: "百慕大",
        en: "Bermuda",
        lat: 32.32,
        lon: -64.76,
    },
    CountryMeta {
        code: "BN",
        zh: "文莱",
        en: "Brunei",
        lat: 4.54,
        lon: 114.73,
    },
    CountryMeta {
        code: "BO",
        zh: "玻利维亚",
        en: "Bolivia",
        lat: -16.29,
        lon: -63.59,
    },
    CountryMeta {
        code: "BR",
        zh: "巴西",
        en: "Brazil",
        lat: -14.24,
        lon: -51.93,
    },
    CountryMeta {
        code: "BS",
        zh: "巴哈马",
        en: "Bahamas",
        lat: 25.03,
        lon: -77.40,
    },
    CountryMeta {
        code: "BT",
        zh: "不丹",
        en: "Bhutan",
        lat: 27.51,
        lon: 90.43,
    },
    CountryMeta {
        code: "BW",
        zh: "博茨瓦纳",
        en: "Botswana",
        lat: -22.33,
        lon: 24.68,
    },
    CountryMeta {
        code: "BY",
        zh: "白俄罗斯",
        en: "Belarus",
        lat: 53.71,
        lon: 27.95,
    },
    CountryMeta {
        code: "BZ",
        zh: "伯利兹",
        en: "Belize",
        lat: 17.19,
        lon: -88.50,
    },
    CountryMeta {
        code: "CA",
        zh: "加拿大",
        en: "Canada",
        lat: 56.13,
        lon: -106.35,
    },
    CountryMeta {
        code: "CD",
        zh: "刚果(金)",
        en: "DR Congo",
        lat: -4.04,
        lon: 21.76,
    },
    CountryMeta {
        code: "CF",
        zh: "中非",
        en: "Central African Rep.",
        lat: 6.61,
        lon: 20.94,
    },
    CountryMeta {
        code: "CG",
        zh: "刚果(布)",
        en: "Congo",
        lat: -0.23,
        lon: 15.83,
    },
    CountryMeta {
        code: "CH",
        zh: "瑞士",
        en: "Switzerland",
        lat: 46.82,
        lon: 8.23,
    },
    CountryMeta {
        code: "CI",
        zh: "科特迪瓦",
        en: "Côte d'Ivoire",
        lat: 7.54,
        lon: -5.55,
    },
    CountryMeta {
        code: "CL",
        zh: "智利",
        en: "Chile",
        lat: -35.68,
        lon: -71.54,
    },
    CountryMeta {
        code: "CM",
        zh: "喀麦隆",
        en: "Cameroon",
        lat: 7.37,
        lon: 12.35,
    },
    CountryMeta {
        code: "CN",
        zh: "中国",
        en: "China",
        lat: 35.86,
        lon: 104.20,
    },
    CountryMeta {
        code: "CO",
        zh: "哥伦比亚",
        en: "Colombia",
        lat: 4.57,
        lon: -74.30,
    },
    CountryMeta {
        code: "CR",
        zh: "哥斯达黎加",
        en: "Costa Rica",
        lat: 9.75,
        lon: -83.75,
    },
    CountryMeta {
        code: "CU",
        zh: "古巴",
        en: "Cuba",
        lat: 21.52,
        lon: -77.78,
    },
    CountryMeta {
        code: "CV",
        zh: "佛得角",
        en: "Cape Verde",
        lat: 16.00,
        lon: -24.01,
    },
    CountryMeta {
        code: "CY",
        zh: "塞浦路斯",
        en: "Cyprus",
        lat: 35.13,
        lon: 33.43,
    },
    CountryMeta {
        code: "CZ",
        zh: "捷克",
        en: "Czechia",
        lat: 49.82,
        lon: 15.47,
    },
    CountryMeta {
        code: "DE",
        zh: "德国",
        en: "Germany",
        lat: 51.17,
        lon: 10.45,
    },
    CountryMeta {
        code: "DJ",
        zh: "吉布提",
        en: "Djibouti",
        lat: 11.83,
        lon: 42.59,
    },
    CountryMeta {
        code: "DK",
        zh: "丹麦",
        en: "Denmark",
        lat: 56.26,
        lon: 9.50,
    },
    CountryMeta {
        code: "DO",
        zh: "多米尼加",
        en: "Dominican Rep.",
        lat: 18.74,
        lon: -70.16,
    },
    CountryMeta {
        code: "DZ",
        zh: "阿尔及利亚",
        en: "Algeria",
        lat: 28.03,
        lon: 1.66,
    },
    CountryMeta {
        code: "EC",
        zh: "厄瓜多尔",
        en: "Ecuador",
        lat: -1.83,
        lon: -78.18,
    },
    CountryMeta {
        code: "EE",
        zh: "爱沙尼亚",
        en: "Estonia",
        lat: 58.60,
        lon: 25.01,
    },
    CountryMeta {
        code: "EG",
        zh: "埃及",
        en: "Egypt",
        lat: 26.82,
        lon: 30.80,
    },
    CountryMeta {
        code: "ER",
        zh: "厄立特里亚",
        en: "Eritrea",
        lat: 15.18,
        lon: 39.78,
    },
    CountryMeta {
        code: "ES",
        zh: "西班牙",
        en: "Spain",
        lat: 40.46,
        lon: -3.75,
    },
    CountryMeta {
        code: "ET",
        zh: "埃塞俄比亚",
        en: "Ethiopia",
        lat: 9.15,
        lon: 40.49,
    },
    CountryMeta {
        code: "FI",
        zh: "芬兰",
        en: "Finland",
        lat: 61.92,
        lon: 25.75,
    },
    CountryMeta {
        code: "FJ",
        zh: "斐济",
        en: "Fiji",
        lat: -17.71,
        lon: 178.07,
    },
    CountryMeta {
        code: "FK",
        zh: "福克兰群岛",
        en: "Falkland Islands",
        lat: -51.80,
        lon: -59.52,
    },
    CountryMeta {
        code: "FR",
        zh: "法国",
        en: "France",
        lat: 46.23,
        lon: 2.21,
    },
    CountryMeta {
        code: "GA",
        zh: "加蓬",
        en: "Gabon",
        lat: -0.80,
        lon: 11.61,
    },
    CountryMeta {
        code: "GB",
        zh: "英国",
        en: "United Kingdom",
        lat: 55.38,
        lon: -3.44,
    },
    CountryMeta {
        code: "GE",
        zh: "格鲁吉亚",
        en: "Georgia",
        lat: 42.32,
        lon: 43.36,
    },
    CountryMeta {
        code: "GH",
        zh: "加纳",
        en: "Ghana",
        lat: 7.95,
        lon: -1.02,
    },
    CountryMeta {
        code: "GI",
        zh: "直布罗陀",
        en: "Gibraltar",
        lat: 36.14,
        lon: -5.35,
    },
    CountryMeta {
        code: "GL",
        zh: "格陵兰",
        en: "Greenland",
        lat: 71.71,
        lon: -42.60,
    },
    CountryMeta {
        code: "GM",
        zh: "冈比亚",
        en: "Gambia",
        lat: 13.44,
        lon: -15.31,
    },
    CountryMeta {
        code: "GN",
        zh: "几内亚",
        en: "Guinea",
        lat: 9.95,
        lon: -9.70,
    },
    CountryMeta {
        code: "GR",
        zh: "希腊",
        en: "Greece",
        lat: 39.07,
        lon: 21.82,
    },
    CountryMeta {
        code: "GT",
        zh: "危地马拉",
        en: "Guatemala",
        lat: 15.78,
        lon: -90.23,
    },
    CountryMeta {
        code: "GU",
        zh: "关岛",
        en: "Guam",
        lat: 13.44,
        lon: 144.79,
    },
    CountryMeta {
        code: "GW",
        zh: "几内亚比绍",
        en: "Guinea-Bissau",
        lat: 11.80,
        lon: -15.18,
    },
    CountryMeta {
        code: "GY",
        zh: "圭亚那",
        en: "Guyana",
        lat: 4.86,
        lon: -58.93,
    },
    CountryMeta {
        code: "HK",
        zh: "中国香港",
        en: "Hong Kong",
        lat: 22.32,
        lon: 114.17,
    },
    CountryMeta {
        code: "HN",
        zh: "洪都拉斯",
        en: "Honduras",
        lat: 15.20,
        lon: -86.24,
    },
    CountryMeta {
        code: "HR",
        zh: "克罗地亚",
        en: "Croatia",
        lat: 45.10,
        lon: 15.20,
    },
    CountryMeta {
        code: "HT",
        zh: "海地",
        en: "Haiti",
        lat: 18.97,
        lon: -72.29,
    },
    CountryMeta {
        code: "HU",
        zh: "匈牙利",
        en: "Hungary",
        lat: 47.16,
        lon: 19.50,
    },
    CountryMeta {
        code: "ID",
        zh: "印度尼西亚",
        en: "Indonesia",
        lat: -0.79,
        lon: 113.92,
    },
    CountryMeta {
        code: "IE",
        zh: "爱尔兰",
        en: "Ireland",
        lat: 53.41,
        lon: -8.24,
    },
    CountryMeta {
        code: "IL",
        zh: "以色列",
        en: "Israel",
        lat: 31.05,
        lon: 34.85,
    },
    CountryMeta {
        code: "IM",
        zh: "马恩岛",
        en: "Isle of Man",
        lat: 54.24,
        lon: -4.55,
    },
    CountryMeta {
        code: "IN",
        zh: "印度",
        en: "India",
        lat: 20.59,
        lon: 78.96,
    },
    CountryMeta {
        code: "IQ",
        zh: "伊拉克",
        en: "Iraq",
        lat: 33.22,
        lon: 43.68,
    },
    CountryMeta {
        code: "IR",
        zh: "伊朗",
        en: "Iran",
        lat: 32.43,
        lon: 53.69,
    },
    CountryMeta {
        code: "IS",
        zh: "冰岛",
        en: "Iceland",
        lat: 64.96,
        lon: -19.02,
    },
    CountryMeta {
        code: "IT",
        zh: "意大利",
        en: "Italy",
        lat: 41.87,
        lon: 12.57,
    },
    CountryMeta {
        code: "JE",
        zh: "泽西岛",
        en: "Jersey",
        lat: 49.21,
        lon: -2.13,
    },
    CountryMeta {
        code: "JM",
        zh: "牙买加",
        en: "Jamaica",
        lat: 18.11,
        lon: -77.30,
    },
    CountryMeta {
        code: "JO",
        zh: "约旦",
        en: "Jordan",
        lat: 30.59,
        lon: 36.24,
    },
    CountryMeta {
        code: "JP",
        zh: "日本",
        en: "Japan",
        lat: 36.20,
        lon: 138.25,
    },
    CountryMeta {
        code: "KE",
        zh: "肯尼亚",
        en: "Kenya",
        lat: -0.02,
        lon: 37.91,
    },
    CountryMeta {
        code: "KG",
        zh: "吉尔吉斯斯坦",
        en: "Kyrgyzstan",
        lat: 41.20,
        lon: 74.77,
    },
    CountryMeta {
        code: "KH",
        zh: "柬埔寨",
        en: "Cambodia",
        lat: 12.57,
        lon: 104.99,
    },
    CountryMeta {
        code: "KP",
        zh: "朝鲜",
        en: "North Korea",
        lat: 40.34,
        lon: 127.51,
    },
    CountryMeta {
        code: "KR",
        zh: "韩国",
        en: "South Korea",
        lat: 35.91,
        lon: 127.77,
    },
    CountryMeta {
        code: "KW",
        zh: "科威特",
        en: "Kuwait",
        lat: 29.31,
        lon: 47.48,
    },
    CountryMeta {
        code: "KY",
        zh: "开曼群岛",
        en: "Cayman Islands",
        lat: 19.31,
        lon: -81.25,
    },
    CountryMeta {
        code: "KZ",
        zh: "哈萨克斯坦",
        en: "Kazakhstan",
        lat: 48.02,
        lon: 66.92,
    },
    CountryMeta {
        code: "LA",
        zh: "老挝",
        en: "Laos",
        lat: 19.86,
        lon: 102.50,
    },
    CountryMeta {
        code: "LB",
        zh: "黎巴嫩",
        en: "Lebanon",
        lat: 33.85,
        lon: 35.86,
    },
    CountryMeta {
        code: "LI",
        zh: "列支敦士登",
        en: "Liechtenstein",
        lat: 47.17,
        lon: 9.56,
    },
    CountryMeta {
        code: "LK",
        zh: "斯里兰卡",
        en: "Sri Lanka",
        lat: 7.87,
        lon: 80.77,
    },
    CountryMeta {
        code: "LR",
        zh: "利比里亚",
        en: "Liberia",
        lat: 6.43,
        lon: -9.43,
    },
    CountryMeta {
        code: "LS",
        zh: "莱索托",
        en: "Lesotho",
        lat: -29.61,
        lon: 28.23,
    },
    CountryMeta {
        code: "LT",
        zh: "立陶宛",
        en: "Lithuania",
        lat: 55.17,
        lon: 23.88,
    },
    CountryMeta {
        code: "LU",
        zh: "卢森堡",
        en: "Luxembourg",
        lat: 49.82,
        lon: 6.13,
    },
    CountryMeta {
        code: "LV",
        zh: "拉脱维亚",
        en: "Latvia",
        lat: 56.88,
        lon: 24.60,
    },
    CountryMeta {
        code: "LY",
        zh: "利比亚",
        en: "Libya",
        lat: 26.34,
        lon: 17.23,
    },
    CountryMeta {
        code: "MA",
        zh: "摩洛哥",
        en: "Morocco",
        lat: 31.79,
        lon: -7.09,
    },
    CountryMeta {
        code: "MC",
        zh: "摩纳哥",
        en: "Monaco",
        lat: 43.74,
        lon: 7.42,
    },
    CountryMeta {
        code: "MD",
        zh: "摩尔多瓦",
        en: "Moldova",
        lat: 47.41,
        lon: 28.37,
    },
    CountryMeta {
        code: "ME",
        zh: "黑山",
        en: "Montenegro",
        lat: 42.71,
        lon: 19.37,
    },
    CountryMeta {
        code: "MG",
        zh: "马达加斯加",
        en: "Madagascar",
        lat: -18.77,
        lon: 46.87,
    },
    CountryMeta {
        code: "MK",
        zh: "北马其顿",
        en: "North Macedonia",
        lat: 41.61,
        lon: 21.75,
    },
    CountryMeta {
        code: "ML",
        zh: "马里",
        en: "Mali",
        lat: 17.57,
        lon: -4.00,
    },
    CountryMeta {
        code: "MM",
        zh: "缅甸",
        en: "Myanmar",
        lat: 21.92,
        lon: 95.96,
    },
    CountryMeta {
        code: "MN",
        zh: "蒙古",
        en: "Mongolia",
        lat: 46.86,
        lon: 103.85,
    },
    CountryMeta {
        code: "MO",
        zh: "中国澳门",
        en: "Macau",
        lat: 22.20,
        lon: 113.54,
    },
    CountryMeta {
        code: "MR",
        zh: "毛里塔尼亚",
        en: "Mauritania",
        lat: 21.01,
        lon: -10.94,
    },
    CountryMeta {
        code: "MT",
        zh: "马耳他",
        en: "Malta",
        lat: 35.94,
        lon: 14.38,
    },
    CountryMeta {
        code: "MU",
        zh: "毛里求斯",
        en: "Mauritius",
        lat: -20.35,
        lon: 57.55,
    },
    CountryMeta {
        code: "MV",
        zh: "马尔代夫",
        en: "Maldives",
        lat: 3.20,
        lon: 73.22,
    },
    CountryMeta {
        code: "MW",
        zh: "马拉维",
        en: "Malawi",
        lat: -13.25,
        lon: 34.30,
    },
    CountryMeta {
        code: "MX",
        zh: "墨西哥",
        en: "Mexico",
        lat: 23.63,
        lon: -102.55,
    },
    CountryMeta {
        code: "MY",
        zh: "马来西亚",
        en: "Malaysia",
        lat: 4.21,
        lon: 101.98,
    },
    CountryMeta {
        code: "MZ",
        zh: "莫桑比克",
        en: "Mozambique",
        lat: -18.67,
        lon: 35.53,
    },
    CountryMeta {
        code: "NA",
        zh: "纳米比亚",
        en: "Namibia",
        lat: -22.96,
        lon: 18.49,
    },
    CountryMeta {
        code: "NC",
        zh: "新喀里多尼亚",
        en: "New Caledonia",
        lat: -20.90,
        lon: 165.62,
    },
    CountryMeta {
        code: "NE",
        zh: "尼日尔",
        en: "Niger",
        lat: 17.61,
        lon: 8.08,
    },
    CountryMeta {
        code: "NG",
        zh: "尼日利亚",
        en: "Nigeria",
        lat: 9.08,
        lon: 8.68,
    },
    CountryMeta {
        code: "NI",
        zh: "尼加拉瓜",
        en: "Nicaragua",
        lat: 12.87,
        lon: -85.21,
    },
    CountryMeta {
        code: "NL",
        zh: "荷兰",
        en: "Netherlands",
        lat: 52.13,
        lon: 5.29,
    },
    CountryMeta {
        code: "NO",
        zh: "挪威",
        en: "Norway",
        lat: 60.47,
        lon: 8.47,
    },
    CountryMeta {
        code: "NP",
        zh: "尼泊尔",
        en: "Nepal",
        lat: 28.39,
        lon: 84.12,
    },
    CountryMeta {
        code: "NZ",
        zh: "新西兰",
        en: "New Zealand",
        lat: -40.90,
        lon: 174.89,
    },
    CountryMeta {
        code: "OM",
        zh: "阿曼",
        en: "Oman",
        lat: 21.47,
        lon: 55.98,
    },
    CountryMeta {
        code: "PA",
        zh: "巴拿马",
        en: "Panama",
        lat: 8.54,
        lon: -80.78,
    },
    CountryMeta {
        code: "PE",
        zh: "秘鲁",
        en: "Peru",
        lat: -9.19,
        lon: -75.02,
    },
    CountryMeta {
        code: "PG",
        zh: "巴布亚新几内亚",
        en: "Papua New Guinea",
        lat: -6.31,
        lon: 143.96,
    },
    CountryMeta {
        code: "PH",
        zh: "菲律宾",
        en: "Philippines",
        lat: 12.88,
        lon: 121.77,
    },
    CountryMeta {
        code: "PK",
        zh: "巴基斯坦",
        en: "Pakistan",
        lat: 30.38,
        lon: 69.35,
    },
    CountryMeta {
        code: "PL",
        zh: "波兰",
        en: "Poland",
        lat: 51.92,
        lon: 19.15,
    },
    CountryMeta {
        code: "PR",
        zh: "波多黎各",
        en: "Puerto Rico",
        lat: 18.22,
        lon: -66.59,
    },
    CountryMeta {
        code: "PS",
        zh: "巴勒斯坦",
        en: "Palestine",
        lat: 31.95,
        lon: 35.23,
    },
    CountryMeta {
        code: "PT",
        zh: "葡萄牙",
        en: "Portugal",
        lat: 39.40,
        lon: -8.22,
    },
    CountryMeta {
        code: "PY",
        zh: "巴拉圭",
        en: "Paraguay",
        lat: -23.44,
        lon: -58.44,
    },
    CountryMeta {
        code: "QA",
        zh: "卡塔尔",
        en: "Qatar",
        lat: 25.35,
        lon: 51.18,
    },
    CountryMeta {
        code: "RO",
        zh: "罗马尼亚",
        en: "Romania",
        lat: 45.94,
        lon: 24.97,
    },
    CountryMeta {
        code: "RS",
        zh: "塞尔维亚",
        en: "Serbia",
        lat: 44.02,
        lon: 21.01,
    },
    CountryMeta {
        code: "RU",
        zh: "俄罗斯",
        en: "Russia",
        lat: 61.52,
        lon: 105.32,
    },
    CountryMeta {
        code: "RW",
        zh: "卢旺达",
        en: "Rwanda",
        lat: -1.94,
        lon: 29.87,
    },
    CountryMeta {
        code: "SA",
        zh: "沙特阿拉伯",
        en: "Saudi Arabia",
        lat: 23.89,
        lon: 45.08,
    },
    CountryMeta {
        code: "SB",
        zh: "所罗门群岛",
        en: "Solomon Islands",
        lat: -9.65,
        lon: 160.16,
    },
    CountryMeta {
        code: "SC",
        zh: "塞舌尔",
        en: "Seychelles",
        lat: -4.68,
        lon: 55.49,
    },
    CountryMeta {
        code: "SD",
        zh: "苏丹",
        en: "Sudan",
        lat: 12.86,
        lon: 30.22,
    },
    CountryMeta {
        code: "SE",
        zh: "瑞典",
        en: "Sweden",
        lat: 60.13,
        lon: 18.64,
    },
    CountryMeta {
        code: "SG",
        zh: "新加坡",
        en: "Singapore",
        lat: 1.35,
        lon: 103.82,
    },
    CountryMeta {
        code: "SI",
        zh: "斯洛文尼亚",
        en: "Slovenia",
        lat: 46.15,
        lon: 14.99,
    },
    CountryMeta {
        code: "SK",
        zh: "斯洛伐克",
        en: "Slovakia",
        lat: 48.67,
        lon: 19.70,
    },
    CountryMeta {
        code: "SL",
        zh: "塞拉利昂",
        en: "Sierra Leone",
        lat: 8.46,
        lon: -11.78,
    },
    CountryMeta {
        code: "SM",
        zh: "圣马力诺",
        en: "San Marino",
        lat: 43.94,
        lon: 12.46,
    },
    CountryMeta {
        code: "SN",
        zh: "塞内加尔",
        en: "Senegal",
        lat: 14.50,
        lon: -14.45,
    },
    CountryMeta {
        code: "SO",
        zh: "索马里",
        en: "Somalia",
        lat: 5.15,
        lon: 46.20,
    },
    CountryMeta {
        code: "SR",
        zh: "苏里南",
        en: "Suriname",
        lat: 3.92,
        lon: -56.03,
    },
    CountryMeta {
        code: "SS",
        zh: "南苏丹",
        en: "South Sudan",
        lat: 6.88,
        lon: 31.31,
    },
    CountryMeta {
        code: "SV",
        zh: "萨尔瓦多",
        en: "El Salvador",
        lat: 13.79,
        lon: -88.90,
    },
    CountryMeta {
        code: "SY",
        zh: "叙利亚",
        en: "Syria",
        lat: 34.80,
        lon: 38.99,
    },
    CountryMeta {
        code: "SZ",
        zh: "斯威士兰",
        en: "Eswatini",
        lat: -26.52,
        lon: 31.47,
    },
    CountryMeta {
        code: "TD",
        zh: "乍得",
        en: "Chad",
        lat: 15.45,
        lon: 18.73,
    },
    CountryMeta {
        code: "TG",
        zh: "多哥",
        en: "Togo",
        lat: 8.62,
        lon: 0.82,
    },
    CountryMeta {
        code: "TH",
        zh: "泰国",
        en: "Thailand",
        lat: 15.87,
        lon: 100.99,
    },
    CountryMeta {
        code: "TJ",
        zh: "塔吉克斯坦",
        en: "Tajikistan",
        lat: 38.86,
        lon: 71.28,
    },
    CountryMeta {
        code: "TL",
        zh: "东帝汶",
        en: "Timor-Leste",
        lat: -8.87,
        lon: 125.73,
    },
    CountryMeta {
        code: "TM",
        zh: "土库曼斯坦",
        en: "Turkmenistan",
        lat: 38.97,
        lon: 59.56,
    },
    CountryMeta {
        code: "TN",
        zh: "突尼斯",
        en: "Tunisia",
        lat: 33.89,
        lon: 9.54,
    },
    CountryMeta {
        code: "TR",
        zh: "土耳其",
        en: "Turkey",
        lat: 38.96,
        lon: 35.24,
    },
    CountryMeta {
        code: "TT",
        zh: "特立尼达和多巴哥",
        en: "Trinidad & Tobago",
        lat: 10.69,
        lon: -61.22,
    },
    CountryMeta {
        code: "TW",
        zh: "中国台湾",
        en: "Taiwan",
        lat: 23.70,
        lon: 120.96,
    },
    CountryMeta {
        code: "TZ",
        zh: "坦桑尼亚",
        en: "Tanzania",
        lat: -6.37,
        lon: 34.89,
    },
    CountryMeta {
        code: "UA",
        zh: "乌克兰",
        en: "Ukraine",
        lat: 48.38,
        lon: 31.17,
    },
    CountryMeta {
        code: "UG",
        zh: "乌干达",
        en: "Uganda",
        lat: 1.37,
        lon: 32.29,
    },
    CountryMeta {
        code: "US",
        zh: "美国",
        en: "United States",
        lat: 37.09,
        lon: -95.71,
    },
    CountryMeta {
        code: "UY",
        zh: "乌拉圭",
        en: "Uruguay",
        lat: -32.52,
        lon: -55.77,
    },
    CountryMeta {
        code: "UZ",
        zh: "乌兹别克斯坦",
        en: "Uzbekistan",
        lat: 41.38,
        lon: 64.59,
    },
    CountryMeta {
        code: "VE",
        zh: "委内瑞拉",
        en: "Venezuela",
        lat: 6.42,
        lon: -66.59,
    },
    CountryMeta {
        code: "VG",
        zh: "英属维尔京群岛",
        en: "British Virgin Islands",
        lat: 18.42,
        lon: -64.64,
    },
    CountryMeta {
        code: "VN",
        zh: "越南",
        en: "Vietnam",
        lat: 14.06,
        lon: 108.28,
    },
    CountryMeta {
        code: "VU",
        zh: "瓦努阿图",
        en: "Vanuatu",
        lat: -15.38,
        lon: 166.96,
    },
    CountryMeta {
        code: "XK",
        zh: "科索沃",
        en: "Kosovo",
        lat: 42.60,
        lon: 20.90,
    },
    CountryMeta {
        code: "YE",
        zh: "也门",
        en: "Yemen",
        lat: 15.55,
        lon: 48.52,
    },
    CountryMeta {
        code: "ZA",
        zh: "南非",
        en: "South Africa",
        lat: -30.56,
        lon: 22.94,
    },
    CountryMeta {
        code: "ZM",
        zh: "赞比亚",
        en: "Zambia",
        lat: -13.13,
        lon: 27.85,
    },
    CountryMeta {
        code: "ZW",
        zh: "津巴布韦",
        en: "Zimbabwe",
        lat: -19.02,
        lon: 29.15,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn country_table_is_sorted_and_unique() {
        for pair in COUNTRIES.windows(2) {
            assert!(
                pair[0].code < pair[1].code,
                "country table out of order: {} >= {}",
                pair[0].code,
                pair[1].code
            );
        }
        assert_eq!(lookup_country("cn").unwrap().zh, "中国");
        assert_eq!(lookup_country("US").unwrap().zh, "美国");
        assert_eq!(lookup_country("hk").unwrap().zh, "中国香港");
    }

    #[test]
    fn classifies_private_tun_cgnat_and_public_ips() {
        assert_eq!(
            classify_special("192.168.0.103".parse().unwrap())
                .unwrap()
                .code,
            "LAN"
        );
        assert_eq!(
            classify_special("198.18.0.1".parse().unwrap())
                .unwrap()
                .code,
            "TUN"
        );
        assert_eq!(
            classify_special("100.64.1.2".parse().unwrap())
                .unwrap()
                .code,
            "CGNAT"
        );
        assert_eq!(
            classify_special("fe80::1".parse().unwrap()).unwrap().code,
            "LINK"
        );
        assert_eq!(
            classify_special("::ffff:192.168.1.5".parse().unwrap())
                .unwrap()
                .code,
            "LAN"
        );
        assert!(classify_special("8.8.8.8".parse().unwrap()).is_none());
        assert!(classify_special("211.154.245.228".parse().unwrap()).is_none());
    }
}
