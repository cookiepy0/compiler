use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use std::collections::BTreeMap;
use std::env;
use std::fs;

fn main() {
    let path = env::args().nth(1).unwrap();
    let data = fs::read(&path).unwrap();
    // ELF32 section headers
    let e_shoff = u32::from_le_bytes(data[32..36].try_into().unwrap()) as usize;
    let e_shentsize = u16::from_le_bytes(data[46..48].try_into().unwrap()) as usize;
    let e_shnum = u16::from_le_bytes(data[48..50].try_into().unwrap()) as usize;
    let e_shstrndx = u16::from_le_bytes(data[50..52].try_into().unwrap()) as usize;
    let sh = |i: usize| -> (u32,u32,u32,u32,u32,u32) {
        let o = e_shoff + i * e_shentsize;
        (
            u32::from_le_bytes(data[o..o+4].try_into().unwrap()),
            u32::from_le_bytes(data[o+4..o+8].try_into().unwrap()),
            u32::from_le_bytes(data[o+12..o+16].try_into().unwrap()),
            u32::from_le_bytes(data[o+16..o+20].try_into().unwrap()),
            u32::from_le_bytes(data[o+20..o+24].try_into().unwrap()),
            u32::from_le_bytes(data[o+24..o+28].try_into().unwrap()),
        )
    };
    let (_, str_off, _, _, _, str_size) = sh(e_shstrndx);
    let strtab = &data[str_off as usize..(str_off + str_size) as usize];
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut total = 0u64;
    let mut avx_examples: BTreeMap<String, String> = BTreeMap::new();
    for i in 0..e_shnum {
        let (name_off, _ty, _flags, addr, off, size) = sh(i);
        let no = name_off as usize;
        let end = strtab[no..].iter().position(|&b| b == 0).map(|p| p+no).unwrap_or(strtab.len());
        let name = String::from_utf8_lossy(&strtab[no..end]);
        if name != ".text" { continue; }
        let bytes = &data[off as usize..(off + size) as usize];
        let mut dec = Decoder::with_ip(32, bytes, addr as u64, DecoderOptions::NONE);
        while dec.can_decode() {
            let ins = dec.decode();
            total += 1;
            let mn = format!("{:?}", ins.mnemonic()).to_ascii_lowercase();
            let feats = ins.cpuid_features();
            let interesting = mn.starts_with('v') || matches!(mn.as_str(), "andn"|"bextr"|"blsi"|"blsmsk"|"blsr"|"bzhi"|"mulx"|"pdep"|"pext"|"rorx"|"sarx"|"shlx"|"shrx"|"tzcnt"|"lzcnt"|"popcnt"|"crc32"|"pblendvb"|"pmulld"|"ptest"|"aesenc"|"pclmulqdq"|"sha1rnds4"|"adcx"|"adox"|"rdrand"|"rdseed"|"movbe"|"pcmpestri"|"pcmpestrm"|"pcmpistri"|"pcmpistrm"|"pclmulqdq"|"pcmpgtq"|"pcmpeqq"|"packusdw"|"pmovzxbw"|"pmovsxbw"|"roundps"|"insertps"|"extractps"|"pinsrb"|"pextrb"|"pinsrd"|"pextrd"|"blendvps"|"blendvpd"|"pblendw"|"phminposuw"|"mpsadbw"|"dpps"|"dppd"|"pcmpgtq")
                || feats.iter().any(|f| !matches!(format!("{f:?}").as_str(), "SSE"|"SSE2"));
            if interesting {
                *counts.entry(mn.clone()).or_default() += 1;
                avx_examples.entry(mn).or_insert_with(|| format!("{:#x}: {:?}", ins.ip(), ins.mnemonic()));
            }
        }
    }
    println!("total={total}");
    let mut v: Vec<_> = counts.iter().collect();
    v.sort_by_key(|(_, c)| std::cmp::Reverse(**c));
    for (mn, c) in v {
        println!("{c:8} {mn:16} e.g. {}", avx_examples.get(mn).map(|s| s.as_str()).unwrap_or(""));
    }
}
