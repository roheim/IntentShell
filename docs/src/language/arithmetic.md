# Arithmetic

`$((expression))` evaluates an integer expression and is replaced by the
result.

```ish
x=7
echo $((1 + 2 * 3))        # 7
echo $(( (1+2) * 3 ))      # 9
echo $((x % 4))            # 3     bare variable names work
echo $(($x - 10))          # -3    so does $x
echo $((x > 3 && x < 10))  # 1
echo $((x == 7 ? 100 : 200))   # 100
echo $((0x10 + 1))         # 17
```

Values are signed 64-bit integers that wrap on overflow. Numbers are decimal or
hexadecimal (`0x1F`). A variable that is unset, empty or not a number counts as
0. `$?` may be used. Whitespace is ignored.

## Operators

From lowest to highest precedence:

| Operators | Meaning |
|---|---|
| `? :` | conditional |
| `\|\|` | logical or |
| `&&` | logical and |
| `\|` | bitwise or |
| `^` | bitwise xor |
| `&` | bitwise and |
| `==` `!=` | equality |
| `<` `<=` `>` `>=` | comparison |
| `<<` `>>` | shifts |
| `+` `-` | addition, subtraction |
| `*` `/` `%` | multiplication, division, remainder |
| `**` | exponentiation (right to left) |
| `-` `+` `!` `~` | unary minus, plus, logical not, bitwise not |
| `( )` | grouping |

Comparisons and the logical operators give `1` or `0`.

## Errors

Division or remainder by zero, and any syntax error, print a message. The
command that needed the value does not run and has status 1, so `set -e` ends a
script there:

```console
$ echo $((1 / 0))
intentshell: arithmetic: division by zero
```

## Assignment

`=`, `+=`, `-=`, `*=`, `/=`, `%=`, `<<=`, `>>=`, `&=`, `^=` and `|=` set a
variable, `++` and `--` change it by one before or after its value is used, and
`,` separates expressions:

```ish
i=0
echo $((i++)) $i        # 0 1
echo $((i += 10))       # 11
echo $((2 ** 10))       # 1024
```

A number with a leading `0` is octal. The value of a variable is always read as
decimal, so `$((month + 1))` works when `month=08`.
