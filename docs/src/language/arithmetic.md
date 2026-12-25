# Arithmetic

`$((expression))` evaluates an expression and is replaced by the result.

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

Whole numbers are signed 64-bit integers that wrap on overflow. They are written
in decimal, hexadecimal (`0x1F`), octal (`017`) or any base from 2 to 64 (`2#101`,
`16#$digits`). A variable that is unset, empty or not a number counts as
0. `$?` may be used. Whitespace is ignored.

## Decimal numbers

A number with a decimal point makes the result a decimal number too. Without
one, `/` drops the remainder:

```ish
echo $((7 / 2)) $((7 / 2.0))    # 3 3.5
echo $((0.5 + 0.25))            # 0.75
echo $((2 ** 0.5 > 1.4))        # 1
```

A decimal result that is whole prints without a point, so `$((1.5 * 2))` is `3`.
The bit operators and shifts need whole numbers. `sh` and `bash` have no
decimal numbers here.

## Commands

`((expression))` calculates and prints nothing. Its status is 0 when the result
is not 0, so it can be a condition. `for` takes three expressions: one to start
with, a condition, and one to run after every turn. Each may be left out.

```ish
((count += 1))
if ((count > 3)) then echo many end

for ((i = 0; i < 3; i++)) do
  echo $i
end
```

With `set -e`, a `((...))` whose result is 0 ends the script, as in `bash`.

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
