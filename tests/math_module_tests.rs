//! Tests for the bundled native `math` module (`modules/math/main.rs`).
//!
//! Each test runs the real `ish` binary against the module with an isolated
//! `INTENTSHELL_HOME`, so the variables file never touches the user's home.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn home() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("ish-math-{}-{n}", std::process::id()))
}

/// Run `script` after loading the module; returns (stdout+stderr, status).
fn run_with(script: &str, envs: &[(&str, &str)]) -> (String, i32) {
    let h = home();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ish"));
    cmd.arg("-c")
        .arg(format!(
            "module load {}\n{script}",
            env!("CARGO_BIN_EXE_ish-module-math")
        ))
        .env("INTENTSHELL_HOME", &h)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let _ = std::fs::remove_dir_all(&h);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (text, out.status.code().unwrap_or(-1))
}

fn run(script: &str) -> String {
    run_with(script, &[]).0
}

macro_rules! math_test {
    ($name:ident, $script:expr, $expected:expr) => {
        #[test]
        fn $name() {
            if false {
                return;
            }
            let out = run($script);
            assert_eq!(out.trim(), $expected, "script: {}", $script);
        }
    };
}

math_test!(calc_precedence, "math '2*(3+4)^2'", "98");
math_test!(calc_decimals, "math '0.1+0.2'", "0.3");
math_test!(calc_power_right_assoc, "math '2^3^2'", "512");
math_test!(calc_unary_minus_power, "math '-2^2'", "-4");
math_test!(calc_functions, "math 'sqrt(16) + log(1000) + 5!'", "127");
math_test!(
    calc_constants,
    "math 'round(pi*100)/100 + floor(e)'",
    "5.14"
);
math_test!(calc_hex_literal, "math '0xff + 1'", "256");
math_test!(calc_words_joined, "math calc 2 + 3", "5");
math_test!(calc_shortcut, "calc '7 % 4'", "3");
math_test!(
    calc_variables_persist,
    "math 'x = 6*7'\nmath 'x + ans'",
    "x = 42\n84"
);
math_test!(
    set_and_vars,
    "math set r 2.5\nmath 'r*2'\nmath vars",
    "r = 2.5\n5\nans = 5\nr = 2.5"
);
math_test!(degrees_mode, "MATH_ANGLE=deg\nmath 'sin(30)'", "0.5");
math_test!(precision_setting, "MATH_PREC=5\nmath '1/3'", "0.33333");

#[test]
fn calc_help() {
    let full = run("math help");
    for script in [
        "calc help",
        "calc --help",
        "calc -h",
        "math calc help",
        "math eval help",
    ] {
        assert_eq!(run_with(script, &[]), (full.clone(), 0), "script: {script}");
    }
}

#[test]
fn calc_errors() {
    if false {
        return;
    }
    let (out, status) = run_with("math '1/0'", &[]);
    assert!(out.contains("division by zero"), "{out}");
    assert_ne!(status, 0);
    let (out, _) = run_with("math 'sqrt(-1)'", &[]);
    assert!(out.contains("negative"), "{out}");
    let (out, _) = run_with("math 'nope + 1'", &[]);
    assert!(out.contains("unknown name"), "{out}");
}

math_test!(stats_median, "math median 5 3 1 4", "3.5");
math_test!(stats_comma_list, "math mean 2,4,6", "4");
math_test!(stats_stddev, "math stddev 2,4,4,4,5,5,7,9", "2.1380899353");
math_test!(
    stats_percentile,
    "math percentile 90 1 2 3 4 5 6 7 8 9 10",
    "9.1"
);
math_test!(stats_mode, "math mode 1 2 2 3 3 3", "3");

#[test]
fn stats_from_file_column() {
    if false {
        return;
    }
    let f = std::env::temp_dir().join(format!("ish-math-data-{}.csv", std::process::id()));
    std::fs::write(&f, "name,score\na,10\nb,20\nc,30\n").unwrap();
    let out = run(&format!(
        "math sum --file {} --col 2 --delim ,\nmath count -f {} -c 2 -d ,",
        f.display(),
        f.display()
    ));
    let _ = std::fs::remove_file(&f);
    assert_eq!(out.trim(), "60\n3");
}

math_test!(conv_length, "math conv 10 km mi", "6.21371192237");
math_test!(conv_attached_unit, "math conv 5ft m", "1.524");
math_test!(conv_temperature, "math conv 100 F C", "37.7777777778");
math_test!(conv_data_size, "math conv 2 GiB MB", "2147.483648");
math_test!(conv_bits_bytes, "math conv 8 Mb MB", "1");
math_test!(
    conv_mismatch,
    "math conv 1 kg m",
    "math: cannot convert mass (kg) to length (m)"
);
math_test!(base_convert, "math base ff 16 2", "11111111");
math_test!(
    base_prefixes,
    "math hex 255\nmath bin 10\nmath dec 0xff",
    "0xff\n0b1010\n255"
);
math_test!(time_human, "math time 3725", "3725 seconds = 1h 2m 5s");
math_test!(time_parse, "math time 1h30m", "5400 seconds = 1h 30m");

math_test!(percent_of, "math percent 15 of 200", "30");
math_test!(percent_change, "math percent change 80 100", "+25%");
math_test!(
    percent_add_reverse,
    "math percent add 200 15\nmath percent reverse 230 15",
    "230\n200"
);
math_test!(round_half_up, "math round 2.675 2", "2.68");
math_test!(round_half_even, "math round 2.5 0 half-even", "2");
math_test!(round_negative_places, "math round 1234 -2", "1200");

#[test]
fn loan_and_interest() {
    if false {
        return;
    }
    let out = run("math loan 200000 5 30");
    assert!(out.contains("payment         1,073.64"), "{out}");
    assert!(out.contains("total interest  186,511.57"), "{out}");
    let out = run("math interest 1000 5 10 monthly");
    assert!(out.contains("final amount     1,647.01"), "{out}");
    let out = run("math loan 1000 6 1 --schedule");
    assert_eq!(out.lines().count(), 13, "{out}");
    assert!(
        out.lines().last().unwrap().trim_end().ends_with("0.00"),
        "{out}"
    );
}

math_test!(prime_list, "math primes 30", "2 3 5 7 11 13 17 19 23 29");
math_test!(factorise, "math factor 360", "360 = 2^3 * 3^2 * 5");
math_test!(gcd_lcm, "math gcd 12 18\nmath lcm 4 6 10", "6\n60");
math_test!(
    divisors,
    "math divisors 28",
    "1 2 4 7 14 28\n(6 divisors, sum 56)"
);
math_test!(totient, "math totient 36", "12");
math_test!(next_prime, "math nextprime 100", "101");

#[test]
fn isprime_status() {
    if false {
        return;
    }
    let (out, status) = run_with("math isprime 97", &[]);
    assert!(out.contains("yes"), "{out}");
    assert_eq!(status, 0);
    let (out, status) = run_with("math isprime 91", &[]);
    assert!(out.contains("no, 91"), "{out}");
    assert_eq!(status, 1);
}

math_test!(
    big_factorial,
    "math big fact 30",
    "265252859812191058636308480000000"
);
math_test!(
    big_multiply,
    "math big mul 123456789123456789 987654321987654321",
    "121932631356500531347203169112635269"
);
math_test!(
    big_power,
    "math big pow 2 100",
    "1267650600228229401496703205376"
);
math_test!(
    big_divmod,
    "math big div 100000000000000000000 7\nmath big mod 100000000000000000000 7",
    "14285714285714285714\n2"
);
math_test!(big_signed_sub, "math big sub 5 12", "-7");
math_test!(big_fib, "math fib 100", "354224848179261915075");
math_test!(big_modpow, "math big modpow 4 13 497", "445");

math_test!(matrix_det, "math matrix det \"1 2;3 4\"", "-2");
math_test!(
    matrix_inverse,
    "math matrix inv \"4 7;2 6\"",
    "0.6  -0.7\n-0.2   0.4"
);
math_test!(
    matrix_mul,
    "math matrix mul \"1 2;3 4\" \"5 6;7 8\"",
    "19  22\n43  50"
);
math_test!(
    matrix_solve,
    "math matrix solve \"2 1;1 3\" \"5;10\"",
    "x1 = 1\nx2 = 3"
);
math_test!(
    matrix_pow_fibonacci,
    "math matrix pow \"1 1;1 0\" 10",
    "89  55\n55  34"
);
math_test!(
    matrix_singular,
    "math matrix inv \"1 2;2 4\"",
    "math: matrix is singular (no inverse)"
);

math_test!(solve_quadratic, "math solve \"x^2 = 4\"", "x = -2\nx = 2");
math_test!(solve_double_root, "math solve \"(x-1)^2\"", "x = 1");
math_test!(
    solve_transcendental,
    "math solve \"cos(x) = x\" -5 5",
    "x = 0.739085133215"
);
math_test!(
    quad_complex,
    "math quad 1 2 5",
    "x1 = -1 + 2i\nx2 = -1 - 2i"
);
math_test!(derivative, "math deriv \"x^3\" 2", "12");
math_test!(integral, "math integral \"sin(x)\" 0 pi", "2");

#[test]
fn plot_and_hist_render() {
    if false {
        return;
    }
    let out = run("math plot \"x^2\" -3 3 --width 30 --height 8");
    assert_eq!(out.lines().count(), 9, "{out}");
    assert!(out.contains('*') && out.contains('|'), "{out}");
    let out = run("math hist 1 2 2 3 3 3 --bins 3");
    assert_eq!(out.lines().count(), 3, "{out}");
    assert!(out.contains('#'), "{out}");
    assert_eq!(run("math spark 1 3 5 7 5 3 1").trim(), "▁▃▆█▆▃▁");
}

#[test]
fn works_with_more_than_nine_numbers() {
    if false {
        return;
    }
    assert_eq!(
        run("math count 1 2 3 4 5 6 7 8 9 10 11 12 13 14").trim(),
        "14"
    );
}

#[test]
fn help_lists_the_areas() {
    if false {
        return;
    }
    let out = run("math help");
    for word in [
        "Statistics",
        "Conversion",
        "Everyday",
        "Numbers",
        "Algebra",
        "Plots",
    ] {
        assert!(out.contains(word), "help is missing {word}: {out}");
    }
}
