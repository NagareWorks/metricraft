"""Cross-check the public Python parser, Rust core and pinned upstream tools."""
import json
import os
from pathlib import Path
import subprocess

from metricraft import ParseError, QueryBuilder as Q
from extensions import FEATURES

ROOT = Path(__file__).resolve().parents[2]
PROMQL_FEATURES = ("promql-experimental-functions",) + FEATURES
FLAGS = "--enable-feature=" + ",".join(PROMQL_FEATURES)
POSITIVE = [
    r'up{job=~`\p{greek}`}', r'up{job=~`\p{ASCII}`}', r'up{job=~`\p{Assigned}`}',
    r'up{job=~`\p{Uppercase Letter}|\p{old-italic}`}',
    'up offset (1s1ms)', 'inf ^ 2', '(-inf) ^ 2', 'a bitand on(job) fill(1) b',
    'bitand', 'sum by(bitxor)(bitor)', '温度{service.name="api"}',
    'a BITAND on(job) group_left(zone) b', '1 bitor 2', 'a bitxor 7',
    r'up{job=~`\Q`}',
    r'up{job!~`\Qapi`}',
    r'up{job=~`\\\Qapi`}',
    r'up{job=~`\Q\E\Qapi`}',
    r'up{"caf\xe9"="x"}',
    r'{"\xff"}', r'{"\xff","\xfe"}', r'up{"\xff"="\xfe"}', r'{"\xff"=~"a+"}',
    r'up{""="api"}', r'up{"\x00"!="api"}', r'sum by ("\n")(up)', r'up + on("\t") other',
    r'{__name__="up",__name__!="\xff"}',
    r'up{job="\xff"}', r'up{job!="\xff"}', r'up{job=~"\xff|a"}',
    r'{job!~"\xff|"}', r'{job=~"\xff"}', r'{__name__="\xff"}',
    r'"\xff"', r'"\377"', r'"\xc3\xa9"', r'"\xc3a\xa9"', r'"a\xfe\x22\x5c\000\xfe"',
    r'label_replace(up,"abc","\xff","job","(.*)")', r'label_join(up,"job","\xff","a","b")',
    r'count_values("\xff",up)', r'label_replace(up,"\xff","abc","job","(.*)")',
    r'up{job=~`(?ii)a`}', r'up{job=~`(?P<x>a)(?P<x>b)`}',
    r'{job=~`(?P<1>a)(?<1>b)`}', r'up{job=~`(?i-i)a`}', r'up{job=~`(?imsU-ii:a)`}',
    r'up{job=~`(?P<x>(?<x>a))`}', r'{job!~`a+(?ii)?`}', r'{job=~`a+(?i)+`}',
    r'up{job=~`a+(?i)\Q\E??`}', r'{job!~`(?)(?i-i)`}',
    r'up{job=~"[a&&b]"}', r'up{job=~`\p{Greek}`}', r'{job=~`\p{Old_Italic}`}',
    r'up{job=~`\p{Cn}|\p{Cs}|\p{Any}`}', r'{job!~`\p{^Greek}*`}',
    r'up{job=~`\p{Beria_Erfe}|\p{Sidetic}|\p{Tai_Yo}|\p{Tolong_Siki}`}',
    r'{job=~`[\P{^Greek}]+`}', r'up{job=~`[\p{Greek}-a]`}',
    r'up{job=~`[\d-\pL]`}', r'up{job=~`[[:alpha:]-z]`}', r'up{job=~`[--a]`}',
    r'up{job=~`[a~~b]`}', r'up{job=~`[[]`}', r'up{job=~`[a-z&&[^x]]`}',
    r'up{job=~`\Q\p{NoSuch}\E`}', r'up{job=~`[[:^space:]]`}',
    r'{job!~`a{1000}\Q\E{0}\Q\E{2}`}', r'up{job=~`a{1000}\Q\E{0,0}\Q\E{2}`}',
    r'up{job=~`((a{1000}){0}){1000}`}',
    r'up{job=~`\Q\E`}', r'up{job=~`\Q`}', r'{job!~`a+\Q\E?`}',
    r'up{job=~`a*\Q\E*`}', r'up{job=~`a+\Q\E??`}',
    '{job=~"a{00}"}', 'up{job=~"a{01}"}', 'up{job=~"a{0,01}"}',
    'up{job=~"a{01,2}"}', 'up{job=~"a{00,}"}', 'up{job=~"a{00,01}"}',
    'up{job=~"a{01}*"}',
    r'up{job=~`\12`}',
    r'{job=~`[\12\77]`}', r'up{job=~`\Q{0}\E`}', r'up{job=~`a+\Q\E{2}`}',
    r'{job!~`a\Q\E?`}', r'{job=~`a{2,01}`}', r'{job=~`a{,2}`}',
    r'up{job=~`\p{L}{01}`}', r'up{job=~`\x{0041}{00}`}',
    'up offset NaN', 'up offset +NAN',
    'up offset -nan', 'up offset --NaN',
    'up offset NaN + 1', 'up offset -NaN @ start()',
    'up[5m] offset NaN anchored', 'up offset (NaN)',
    'up offset (NaN+1s)', 'up offset -(NaN)',
    'up offset ((NaN)^0)', 'up offset (1/NaN)',
    'up offset min_of(1m,NaN)', 'up offset (NaN) smoothed',
    'up offset 0[5m]', 'up smoothed[5m]',
    'up anchored', 'up anchored anchored',
    'up anchored[5m] anchored', 'up smoothed[5m:]',
    'up anchored[5m:1m]', 'up anchored[1m+1s]',
    'up offset 0s anchored[5m]', 'up offset -0s @ 120 offset 60s',
    'up offset 0w offset (60s)', 'up[5m:] offset 0 offset 1m',
    'up[2m] offset 0 offset -3m', 'up @ start() offset 0s offset 5s',
    'up offset 4.99e-10[5m]', 'up offset 0[5m] offset 1m',
    'up anchored @ 0 anchored', 'up[5m] smoothed offset 0 smoothed offset 2s',
    'up smoothed offset 0s[5m] @ start() smoothed',
    'sum by(job,job)(up)',
    'sum without(zone,zone,job,zone)(up)',
    'sum by("job",job)(up)',
    'sum by (job,zone,job) (up)',
    'up + on(job,job) down',
    'up + ignoring(zone,zone) down',
    'up + on(job) group_left(zone,zone) down',
    'up + on(job,job) group_right(zone,zone) down',
    'up + on(job,job) group_left(zone,zone) down',
    'up + ignoring(job,job) group_left(job,job) down',
    'up or on(job,job) down',
    'sum by(__name__,__name__)(up)',
    'sum by("a.b","a.b")(up)',
    'sum by(job,job) (sum by(job,job)(up))',
    'up offset (1h) + 2', '(up offset (1h)) + 2',
    'up offset -(2)^2 + 1', 'up offset --2^2 + 1',
    'up offset step() @ 0 + 1', 'up @ 0 offset step() + 1',
    'up[+1]', 'up[(step())]', 'up[1+1]', 'up[5m:step()]', 'up offset (1h*2)',
    'up[range():step()]', 'up[range():]', 'up[step():5m]', 'up[+5m:+1m]',
    'up[((0))]', 'up[-(0)]', 'up[1/(0)]', 'up[1%(-0)]',
    'up[2^3^2]', 'up[(-2)^2]', 'up[-2^2]', 'up[2^-2]',
    'up[min_of(range(), max_of(step(), 5m))]',
    'up offset -2^2', 'up offset -(1h*2)', 'up offset step()^2',
    'up offset min_of(1h,2*step())', 'up offset (0)',
    'rate(up[5m*2] offset (step()) @ end() smoothed)',
    'rate(up[5m] @ start() offset (1h*2) anchored)',
    'integral(up[5m])', 'integral(up[5m], 0)', 'integral(up[5m], 1)', 'integral(up[5m], 2)',
    'sum by(on)(up)', 'a + on(group_left) b', 'sum by("on")(up)',
    'sum by(bool,atan2,by,offset)(up)',
    r'up{job="\uFFFD"}', r'up{job="\xef\xbf\xbd"}', r'{"\uFFFD"}',
    r'"\uFFFD"', 'up # \ufffd\n', '0x12E+2', '0x_E+2', '0xEE1',
    'sum by(foo:bar)(up)', 'sum without(:zone)(up)', 'a + on(foo:bar) group_left(:zone) b',
    'sum by("NaN","Inf","without")(up)', 'a / on("Inf") group_left("without") b',
    'rate(up[5m] offset 1h smoothed)', 'rate(up[5m] @ 0 anchored)',
    'rate(up[5m] offset 1h @ 0 smoothed)', 'up offset 1h smoothed',
    'rate(up[5m] @ start() smoothed)', 'rate(up[5m] @ end() anchored)',
    'rate(up[5m] offset 1h @ start() smoothed)',
    'rate(up[5m] @ end() offset 1h anchored)',
    'up > bool on() 0', 'a + ignoring() 1', '1 + on() group_left(job) a',
    '1 > bool ignoring() 2', '1 + ignoring() group_right(job) a',
    r'up{job=~`[a]\Q[x]\E`}', r'up{job=~`[^]]\Qa\E`}',
    r'up{job=~`[[:alpha:]]\Qa\E`}',
    r'up{job=~`\Q\\E()`}', r'up{job=~`\Q\\\E[ab]`}',
    r'up{job=~`(?<job_1>a)`}', r'up{job=~`\p{LC}+`}',
    'sum(rate(up{job="api"}[5m])) by (job,)', 'a / on(job) group_left(zone) b',
    'up @ start() offset -1h', 'up[1h:] @ end()', 'up[0x10]', 'up[010]',
    'up @ 010', 'up @ 0x10', 'up @ 1h', 'up offset 0w', 'up offset +1h',
    'up # comment\r + other', 'up{job="a\rb"}', 'up{job=`a\rb`}',
    r'{"温度","job-name"="a\"b\n",zone!~`ap.*`}',
    r'up{job="\xC3\xA9\u4e2d\U0001F600\101"}',
    r'label_replace(up, "host", "$1", "instance", `([^:]+):.*`)',
    'with', ':', ':metric:name', 'vector(-Inf)', 'vector(NaN)',
    'a + fill(-1) b', 'a + fill(+1) b', 'a + fill(NaN) b', 'a + fill_left',
    '{"up","other"}', '{bool="x"}', '{NaN="x"}',
    'sum by () (up)', 'SUM(up)', 'a + on() group_left b',
    '08', '1_000', '0xE+2', '0x_A', '1_2.3_4', '0_7', '0_8', '0s0ms',
    r'up{job=~`\p{L}+`}', r'up{job=~`\Qapi.+\E`}', r'up{job=~`\141`}',
]
NEGATIVE = [
    'info(up,{})', 'a bitand bool b', 'a bitor b[5m]', '1 bitxor on(job) a',
    'abs("s")', 'scalar("1.25")', 'sgn("s")',
    r'up{"\xff"}', r'{"\xff"=~".*"}', r'up{"\xff"=~"["}', 'sum by ("")(up)', 'up + on("") other',
    r'{job!="\xff"}', r'{job=~"\xff|"}', r'up{job=~".*\xff"}',
    r'up{job=~"\xff|x\\+"}', r'up{__name__="\xff"}',
    r'"\400"', r'"\777"', r'"\xff" + up', r'"\xff" + "\xfe"',
    r'sum by ("\xff")(up)', r'up + on("\xff") other',
    r'up{job=~`(?--i:a)`}', r'up{job=~`(?i-)`}', r'up{job=~`(?i-m-s:abc)`}',
    r'up{job=~`(?P<>a)`}', r'up{job=~`(?P<a-b>b)`}', r'up{job=~`(?<=a)b`}',
    r'up{job=~`a{999}(?i){2}`}', r'up{job=~`(?ii)?`}', r'{job=~`a+(?i)?`}',
    r'up{job=~`\p{Grek}`}', r'up{job=~`\p{sc=Greek}`}',
    r'up{job=~`\p{Unknown}`}', r'up{job=~`\p{^^Greek}`}',
    r'{job=~`\p{Greek}*`}', r'up{job=~`[a-\p{Greek}]`}', r'up{job=~`[a--b]`}',
    r'up{job=~`[a-\d]`}', r'up{job=~`[[:bad:]]`}', r'up{job=~`[z-a]`}',
    r'up{job=~`a{1000}\Q\E{0,}\Q\E{2}`}', r'up{job=~`a{1001}\Q\E{0}`}',
    r'up{job=~`a{500}\Q\E{3}\Q\E{0}`}',
    r'{job=~`\Q\E`}', r'{job!~`a+\Q\E+`}', r'up{job=~`\Q\E?`}',
    r'up{job=~`a+\Q\E?*`}', r'up{job=~`a{2}\Q\E{501}`}', r'up{job=~`\7`}',
    r'up{job=~`\x\Q\E41`}', r'up{job=~`\x{4\Q\E1}`}', r'up{job=~`\p{\Q\EL}`}',
    r'up{job=~`(?i\Q\E:x)`}', r'up{job=~`(?P<\Q\En>a)`}',
    'up offset Inf', 'up offset -Inf',
    'up offset (Inf)', 'up @ NaN',
    'up[NaN]', 'up[(NaN)]',
    'up[5m:NaN]', 'up[NaN+1s:1m]',
    'up[5m:1+NaN]', 'up offset NaN offset 1m',
    'up offset NaN[5m]', 'sum(up) offset NaN',
    'up offset (NaN/0)',
    'up offset 5e-10[5m]', 'up offset (0s)[5m]',
    'up @ 0[5m]', 'up offset 0s @ start()[5m]',
    'up anchored[5m] smoothed', 'up smoothed anchored',
    'up[5m:] anchored', 'up[5m] anchored[5m]',
    '(up) anchored', 'up offset 1m offset 0s',
    'up offset 0s @ 1 offset 1m @ 0',
    'up + on(job,job) group_left(job) down',
    'up + on(job) group_left(job) down',
    'up offset (1h) + down',
    'up[1/0]', 'up[1%-0]', 'up[0]', 'up[-1]', 'up[1:0]',
    'up[abs(1)]', 'up[up]', 'up[step(1)]', 'up[min_of(1)]',
    'up[max_of(1,2,3)]', 'up[1>0]', 'up[1 + on() 2]',
    'up[9223372037+1]', 'up @ (1+2)', 'up offset (1+2) offset 1',
    'o\u0308', 'a\u0345', 'a١', 'ⅰ', '😀', '.name', '1name',
    'up{a١="x"}', 'sum by(o\u0308)(up)',
    'up{job="\ufffd"}', '"\ufffd"', 'up{job=`\ufffd`}',
    '0x_1e', '0x1_e', '0x1_EF', '0x1E+2', '0x1E-2', '0x1E', '0xEE',
    r'{job=~`a+\Q\E?`}',
    'up{foo:bar="x"}', '{job!~"a{00}"}',
    'info(up,({}))', 'info(up,({job="x"}))', 'sum by(without)(up)',
    r'up{job="\x+1"}', r'up{job="\u+123"}', r'up{job="\U+0000041"}',
    r'up{job=~`a++`}', r'up{job=~`a**`}', r'up{job=~`a?*`}', r'up{job=~`a{2}*`}',
    r'up{job=~`(?<é>.)`}', r'up{job=~`(?P<a.b>.)`}',
    r'up{job=~`[\Qa\E]`}', r'up{job=~`[]\Qa\E]`}',
    r'up{job=~`[^]\Qa\E]`}', r'up{job=~`[[:alpha:]\Qa\E]`}',
    r'up{job=~`\Q\\E(`}', r'up{job=~`\Q\\\E(?x)a`}', r'{job=~`\Q\\E*`}',
    'up > bool on(job) 0', 'up + on() fill(0) 1',
    '', 'up trailing', 'rate(up[5m]', 'up{job=api}', 'rate(up)', '{}',
    '{job=~".*"}', r'up{job=~"(?=a)"}', r'up{job="bad\q"}', 'up + bool other',
    '1 > 2', 'sum by(job)(up) without(zone)', 'unknown(up)', 'RATE(up[5m])',
    'up + on(job) on(zone) other', 'up * group_left(zone) other', 'abs(up,)',
    'up offset 1h offset 2h', 'up @ 1 @ 2', '(up)[5m]', '(up + x)[5m]',
    'up{"another"}', 'up{__name__="other"}', 'up{__name__=~"a.*"}',
    '0xFFFFFFFFFFFFFFFF', '1__000', '1e999', '0x', 'up @ 1e20', 'up[1000y]',
    '(up) offset 1h', '(up) @ 0', '(up) smoothed', 'up offset 1h[5m]',
    'a + fill((1)) b', 'a + fill_left(0) fill_left(1) b', 'sum by(NaN)(up)',
    r'up{job=~"(?x)ab"}', r'up{job=~"a{1001}"}', r'up{job=~`\1`}',
    r'up{job=~`\u0061`}', 'up[]', 'up[:]', r'up{job="\ud800"}', 'up\v+other',
]
UNSUPPORTED = []


def _public_result(source, row, mode, features):
    """Compare the ABI-backed builder to one Rust result, including byte offsets."""
    reference = bytes.fromhex(row[-1]).decode()
    try:
        tree = Q.parse(source, mode, features=features)
    except ParseError as error:
        if row[0] != "err":
            raise AssertionError((source, error, reference)) from error
        actual = (error.kind, error.start, error.end)
        expected = (row[1].lower(), int(row[2]), int(row[3]))
        if actual != expected:
            raise AssertionError((source, actual, expected)) from error
        return "err", row[1], reference

    if row[0] != "ok" or not isinstance(tree, Q) or not tree.node_kind() or not tree.value_type():
        raise AssertionError((source, row, reference))
    text = tree.build(mode, features=features)
    if text != reference:
        raise AssertionError((source, text, reference))
    reopened = Q.parse(text, mode, features=features)
    if reopened.build(mode, features=features) != text:
        raise AssertionError(("unstable roundtrip", source, text))
    for index, child in enumerate(tree.children()):
        if not child.shares_node(tree.at_path([index])):
            raise AssertionError(("child identity differs", source, index))
    return "ok", None, text


def native(texts, utf8_names=False, mode="promql"):
    """Hex framing also covers embedded newlines and non-ASCII string data."""
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    subprocess.run(["cargo", "build", "-p", "metricraft-core", "--example", "parse_queries", "--locked"], cwd=ROOT, check=True)
    binary = target / "debug/examples" / ("parse_queries.exe" if os.name == "nt" else "parse_queries")
    command = [str(binary)] + (["--unquoted-utf8-names"] if utf8_names else [])
    if mode == "metricsql":
        command.append("--metricsql")
    process = subprocess.run(command, input="".join(text.encode().hex() + "\n" for text in texts), text=True, capture_output=True)
    if process.returncode:
        raise AssertionError("native parser bridge failed:\n" + process.stderr)
    rows = [line.split("\t") for line in process.stdout.splitlines()]
    if len(rows) != len(texts):
        raise AssertionError("native parser response count differs")
    # Match the Rust bridge's PromQL flags. Exercise default MetricsQL settings.
    features = PROMQL_FEATURES + ("promql-extended-range-selectors",) if mode == "promql" else ()
    if utf8_names:
        features += ("promql-unquoted-utf8-names",)
    return [_public_result(source, row, mode, features) for source, row in zip(texts, rows)]


def check_rules(texts, path, valid, utf8_names=False):
    path.write_text(json.dumps({"groups": [{"name": "parser", "rules": [
        {"record": "parser_" + str(i), "expr": text} for i, text in enumerate(texts)
    ]}]}, ensure_ascii=False), encoding="utf-8")
    flags = FLAGS + (",promql-unquoted-utf8-names" if utf8_names else "")
    # RE2 diagnostics may include the rejected pattern's raw bytes.
    process = subprocess.run(["promtool", flags, "check", "rules", "--lint=none", str(path)],
                             capture_output=True, text=True, encoding="utf-8", errors="backslashreplace")
    if (process.returncode == 0) != valid:
        context = repr(texts) if len(texts) < 5 else str(len(texts)) + " queries"
        raise AssertionError("promtool acceptance differs: " + context + "\n" + process.stdout + process.stderr)


def check(generated, directory):
    originals = [(name, text) for name, text, mode in generated if mode == "promql"]
    all_texts = [text for _, text in originals] + POSITIVE + NEGATIVE + UNSUPPORTED
    results = native(all_texts)
    accepted = []
    for (name, text), (status, kind, value) in zip(originals, results):
        assert status == "ok", (name, text, kind, value)
        accepted.append(value)
    index = len(originals)
    for text, (status, _, value) in zip(POSITIVE, results[index:]):
        assert status == "ok", (text, value)
        accepted.extend([text, value])
    index += len(POSITIVE)
    for i, (text, (status, _, value)) in enumerate(zip(NEGATIVE, results[index:])):
        assert status == "err", (text, value)
        check_rules([text], directory / ("invalid-" + str(i) + ".json"), False)
    index += len(NEGATIVE)
    for text, (status, kind, value) in zip(UNSUPPORTED, results[index:]):
        assert (status, kind) == ("err", "Unsupported"), (text, value)
    check_rules(accepted + UNSUPPORTED, directory / "parsed-rules.json", True)
    check_names(directory)
    check_results(directory)
    print("Rust and Python PromQL parsing: {} generated roundtrips, {} extra valid, {} invalid, {} unsupported witnesses.".format(len(originals), len(POSITIVE), len(NEGATIVE), len(UNSUPPORTED)))


def check_names(directory):
    positive = [
        'http.server.duration{service.name="api",区域="east"}',
        'sum by(service.name,区域)(http.server.duration)',
        '温度 + on(service.name) group_left(区域) 限额',
        'foo..bar', 'foo.', 'Inf.total', 'NaN.total', 'K',
    ]
    # Newly assigned Unicode 17 letters must match the pinned Go tables.
    for letter in ('\U00011db0', '\U0001e6c0', '\U000323b0'):
        positive.extend([letter, 'up{' + letter + '="x"}', 'sum by(' + letter + ')(up)'])
    negative = ['o\u0308', 'a\u0345', 'a١', 'ⅰ', '😀', '.name', '1name']
    rendered = []
    for source, (status, _, text) in zip(positive, native(positive, utf8_names=True)):
        assert status == 'ok', (source, text)
        rendered.append(text)
    check_rules(positive + rendered, directory / 'utf8-names.json', True, utf8_names=True)
    check_rules(rendered, directory / 'quoted-names.json', True)
    for i, (source, (status, _, text)) in enumerate(zip(negative, native(negative, utf8_names=True))):
        assert status == 'err', (source, text)
        check_rules([source], directory / ('invalid-name-' + str(i) + '.json'), False, utf8_names=True)
    print("Unicode names with the legacy flag: {} valid and {} invalid witnesses.".format(len(positive), len(negative)))


def check_results(directory):
    samples = lambda labels, value: [{"labels": labels, "value": value}]
    cases = [
        ('vector(1 + 6 bitand 3 * 2)', samples("{}", 5)),
        ('vector(7 bitxor 1 bitor 1)', samples("{}", 7)),
        ('vector(1 bitor 2 ^ 3)', samples("{}", 9)),
        ('vector(min_of(NaN, 5))', samples("{}", 5)),
        ('vector(max_of(4, NaN))', samples("{}", 4)),
        ('sum(requests_total offset min_of(1m, NaN))', samples("{}", 1620)),
        (r'sum(requests_total{instance=~`\Qa`})', samples("{}", 600)),
        (r'sum(requests_total{"\xff"!="api"})', samples("{}", 1800)),
        (r'sum by ("\x00")(requests_total)', samples("{}", 1800)),
        (r'sum(requests_total{job!="\xff"})', samples("{}", 1800)),
        (r'sum(requests_total{instance=~"\xff|a"})', samples("{}", 600)),
        (r'sum(label_replace(requests_total,"x","\xff","job","(.*)"))', samples("{}", 1800)),
        (r'sum(label_join(requests_total,"x","\xff","job","instance"))', samples("{}", 1800)),
        (r'sum(requests_total{instance=~`(?ii)A`})', samples("{}", 600)),
        (r'sum(requests_total{instance=~`(?i-i)A`})', []),
        (r'sum(requests_total{instance=~`(?P<x>a)|(?P<x>b)`})', samples("{}", 1800)),
        (r'sum(requests_total{job=~`\p{Latin}+`})', samples("{}", 1800)),
        (r'sum(requests_total{job=~`\p{Greek}+`})', []),
        (r'sum(requests_total{job=~`\P{^Latin}+`})', samples("{}", 1800)),
        (r'sum(requests_total{instance=~`[a&&b]`})', samples("{}", 1800)),
        (r'sum(requests_total{instance=~`a{01}|b`})', samples("{}", 1200)),
        (r'sum(requests_total{instance=~`a+\Q\E?`})', samples("{}", 600)),
        (r'sum(requests_total{instance=~`a|\77`})', samples("{}", 600)),
        ('requests_total offset NaN', []),
        ('sum(requests_total offset ((NaN)^0))', samples("{}", 1620)),
        ('sum(requests_total anchored)', samples("{}", 1800)),
        ('sum(rate(requests_total smoothed[5m] smoothed))', samples("{}", 3)),
        ('sum(rate(requests_total anchored offset 0s[5m]))', samples("{}", 3)),
        ('sum(requests_total offset 0 @ 120 offset 60s)', samples("{}", 180)),
        ('sum(max_over_time(requests_total anchored[5m:1m]))', samples("{}", 1800)),
        ("vector(1 + 2 * 3)", samples("{}", 7)),
        ("vector(-2 ^ 2)", samples("{}", -4)),
        ("vector((-2) ^ 2)", samples("{}", 4)),
        ("vector(2 ^ 3 ^ 2)", samples("{}", 512)),
        ("vector(010 + 08 + 0xE + 1_000)", samples("{}", 1030)),
        ("vector(1118ms == bool 1.118)", samples("{}", 0)),
        ("vector(1s118ms == bool 1.1179999999999999)", samples("{}", 1)),
        ("vector(-1118ms == bool -1.118)", samples("{}", 0)),
        ("vector(1 < bool 2)", samples("{}", 1)),
        ("vector(1 < bool on() 2)", samples("{}", 1)),
        ("sum(requests_total) + ignoring() group_left(job) 1", samples("{}", 1801)),
        ('sum by(job,job)(rate(requests_total[5m]))', samples('{job="api"}', 3)),
        ('sum by(job,job)(rate(requests_total[5m])) / on(job,job) group_left(team,team) quota',
         samples('{job="api",team="core"}', 1)),
        ('sum by(job)(rate(requests_total{instance=~"a|b"}[5m])) > 2', samples('{job="api"}', 3)),
        ('sum without(instance)(rate(requests_total[5m]))', samples('{job="api"}', 3)),
        ('sum by(job)(rate(requests_total[5m])) / on(job) group_left(team) quota', samples('{job="api",team="core"}', 1)),
        ('requests_total{instance="a"} @ 120 offset 60s', samples('requests_total{job="api",instance="a"}', 60)),
        ('max_over_time((sum(rate(requests_total[2m])))[5m:1m])', samples("{}", 3)),
        ('sum by(job)(rate(requests_total[5m])) > 200', []),
        ('requests_total{instance="a"} @ 120 offset step() + 1', samples('{job="api",instance="a"}', 121)),
        ('requests_total{instance="a"} offset step() @ 120 + 1', samples('{job="api",instance="a"}', 121)),
        ('requests_total{instance="a"} @ 120 offset (60s) + 1', samples('requests_total{job="api",instance="a"}', 0)),
        ('(requests_total{instance="a"} @ 120 offset (60s)) + 1', samples('{job="api",instance="a"}', 61)),
        ('requests_total{instance="a"} @ 120 offset -(2)^2', samples('{job="api",instance="a"}', 14400)),
        ('requests_total{instance="a"} @ 120 offset +(2)^2', samples('{job="api",instance="a"}', 3600)),
        ('requests_total{instance="a"} @ 120 offset -(2) * 2', samples('{job="api",instance="a"}', 240)),
        ('requests_total{instance="a"} @ 120 offset --2^2 + 1', samples('requests_total{job="api",instance="a"}', 60)),
        ('sum(count_over_time(requests_total[2^3^2]))', samples("{}", 18)),
        ('sum(count_over_time(requests_total[(2^3)^2]))', samples("{}", 4)),
        ('sum(rate(requests_total[max_of(step(), 5m)]))', samples("{}", 3)),
        ('max_over_time((sum(rate(requests_total[2m])))[5m*1:30s*2])', samples("{}", 3)),
        ('requests_total{instance="a"} @ 120 offset (30s*2)', samples('requests_total{job="api",instance="a"}', 60)),
        ('requests_total{instance="a"} @ 120 offset 60s + 1', samples('{job="api",instance="a"}', 61)),
        ('requests_total{instance="a"} @ 120 offset (60s + 1)', samples('requests_total{job="api",instance="a"}', 0)),
    ]
    normalized = native([text for text, _ in cases])
    checks = []
    for (text, expected), (status, _, rendered) in zip(cases, normalized):
        assert status == "ok", (text, rendered)
        for query in (text, rendered):
            checks.append({"expr": query, "eval_time": "10m", "exp_samples": expected})
    path = directory / "parser-evaluation.json"
    path.write_text(json.dumps({"evaluation_interval": "1m", "tests": [{
        "interval": "1m", "input_series": [
            {"series": 'requests_total{job="api",instance="a"}', "values": "0+60x10"},
            {"series": 'requests_total{job="api",instance="b"}', "values": "0+120x10"},
            {"series": 'quota{job="api",team="core"}', "values": "3+0x10"},
        ], "promql_expr_test": checks,
    }]}), encoding="utf-8")
    subprocess.run(["promtool", FLAGS, "test", "rules", str(path)], check=True)
    print("Prometheus evaluated {} original/parsed query pairs against fixed samples.".format(len(cases)))


def check_extended_results(client, start, report, compare):
    # Compare parsed boundary modifiers using the running server's timestamps.
    inputs = [
        ('before_range', 'sum(rate(mc_requests_total{job="api"} smoothed[5m] offset 1m smoothed))'),
        ('zero_offset', 'sum(rate(mc_requests_total{job="api"} anchored offset 0s[5m] offset 1m))'),
        ('smoothed', 'sum(rate(mc_requests_total{job="api"}[5m] offset 1m smoothed))'),
        ('anchored', 'sum(rate(mc_requests_total{job="api"}[5m] @ ' + str(start + 600) + ' anchored))'),
        ('smoothed_start', 'sum(rate(mc_requests_total{job="api"}[5m] @ start() smoothed))'),
        ('anchored_end', 'sum(rate(mc_requests_total{job="api"}[5m] @ end() offset 1m anchored))'),
    ]
    for (name, source), (status, _, text) in zip(inputs, native([text for _, text in inputs])):
        assert status == "ok", (source, text)
        row = {"mode": "promql", "name": "parser_" + name, "source": source, "query": text,
               "expected": [({}, 15)], "status": "failed"}
        report["cases"].append(row)
        for key, query in (("original", source), ("actual", text)):
            result = client.query(query, time=start + 600)
            row[key] = result.data
            compare(result, row["expected"], start + 600)
        row["status"] = "passed"

    # Query-time step()/range() must retain their meaning after normalization.
    dynamic = [
        ('duration_step', 'sum(mc_temperature{job="api"} offset step())', [21, 24, 27]),
        ('duration_range', 'sum(mc_temperature{job="api"} offset range())', [18, 21, 24]),
    ]
    for (name, source, values), (status, _, text) in zip(dynamic, native([q for _, q, _ in dynamic])):
        assert status == "ok", (source, text)
        expected = [[start + 480 + 60 * i, value] for i, value in enumerate(values)]
        row = {"mode": "promql", "name": "parser_" + name, "source": source,
               "query": text, "expected": expected, "status": "failed"}
        report["cases"].append(row)
        for key, query in (("original", source), ("actual", text)):
            result = client.query_range(query, start=start + 480, end=start + 600, step="60s")
            row[key] = result.data
            assert result.is_success and not result.is_partial and result.result_type == "matrix", row
            assert len(result.result) == 1 and result.result[0]["metric"] == {}, row
            assert [[float(t), float(v)] for t, v in result.result[0]["values"]] == expected, row
        row["status"] = "passed"
