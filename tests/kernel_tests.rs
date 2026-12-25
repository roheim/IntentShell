//! The `kernel` builtin: its parsers, and settings read from a made-up tree.

use intentshell::kernel::*;

#[test]
fn module_lists_are_read() {
    let linux = parse_proc_modules(
        "nf_nat 57344 2 xt_nat,xt_MASQUERADE, Live 0x0000000000000000\n\
         loop 40960 0 - Live 0x0000000000000000\n",
    );
    assert_eq!(linux[0].name, "nf_nat");
    assert_eq!(linux[0].size, 57344);
    assert_eq!(linux[0].used_by, "xt_nat,xt_MASQUERADE");
    assert_eq!(linux[1].used_by, "");
    let mac = parse_kextstat(
        "   12    3 0xffffff7f80000000 0x2000     0x2000     com.apple.kpi.bsd (22.1.0) 1A <7>\n",
    );
    assert_eq!(
        (mac[0].name.as_str(), mac[0].size),
        ("com.apple.kpi.bsd", 8192)
    );
    let win = parse_driverquery("\"ACPI\",\"ACPI Driver\",\"Kernel\",\"\"\n");
    assert_eq!(win[0].name, "ACPI");
}

#[test]
fn setting_names_stay_inside_the_tree() {
    let root = std::path::Path::new("/proc/sys");
    assert_eq!(
        param_path(root, "net.ipv4.ip_forward").unwrap(),
        root.join("net").join("ipv4").join("ip_forward")
    );
    assert!(param_path(root, "net.ipv4.conf.eth0/100.forwarding")
        .unwrap()
        .to_string_lossy()
        .contains("eth0.100"));
    for bad in ["", "..", "a..b", "/etc/passwd", "a.//.b", "a b", "a;b"] {
        assert!(param_path(root, bad).is_err(), "{bad}");
    }
}

#[test]
fn settings_are_listed_and_matched() {
    let d = std::env::temp_dir().join(format!("ish-kernel-{}", std::process::id()));
    std::fs::create_dir_all(d.join("vm")).unwrap();
    std::fs::write(d.join("vm").join("swappiness"), "60\n").unwrap();
    let mut out = Vec::new();
    read_params(&d, "", &mut out);
    assert_eq!(out, [("vm.swappiness".to_string(), "60".to_string())]);
    assert!(name_matches("vm.swappiness", "swap"));
    assert!(name_matches("vm.swappiness", "vm.*"));
    assert!(!name_matches("vm.swappiness", "net.*"));
    assert_eq!(
        parse_sysctl("kern.ostype: Darwin\nnoise\n"),
        [("kern.ostype".to_string(), "Darwin".to_string())]
    );
}
