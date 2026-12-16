"""Native MetricsQL parser witnesses against pinned upstream syntax and values."""
import json
import subprocess

from parsing import ROOT, native

WITH_EXPRESSIONS = [
    'WITH(f(x)=x) f(-up)',
    'WITH(f(x)=x) f(up + -down)',
    'WITH(f(x)=x) f((up)[5m:])',
    'WITH(f(x)=x) f(abs(-up))',
    'WITH(f(x)=x) f((up,down)[1m:])',
    'WITH(f(x)=x) f((up) offset 5m)',
    'WITH(f(x)=x) f(-(up,down))',
    'WITH(k=(job), f(x)=sum by(x)(up)) f(k)',
    'WITH(k=(job,zone), f(x)=sum by(x)(up)) f(k)',
    'with (f(x) = sum(m) by (x)) f(foo)',
    'with (f(x) = sum(m) by (x)) f((foo, bar, foo))',
    'with (f(x) = sum(m) without (x,y)) f((a, b))',
    'with (f(x) = sum(m) without (y,x)) f((a, y))',
    'with (f(x,y) = a + on (x,y) group_left (y,bar) b) f(foo,())',
    'with (f(x,y) = a + on (x,y) group_left (y,bar) b) f((foo),())',
    'with (f(x,y) = a + on (x,y) group_left (y,bar) b) f((foo,xx),())',
    'WITH (f(x)=sum by(x)(up)) f(())',
    'WITH (f(x)=sum by(x)(up)) f((job))',
    'WITH (f(x)=sum by(x)(up),g(y)=f(y)) g((job,zone))',
    'WITH (f(x)=up + ignoring(x) group_right(x) down) f(job)',
    'WITH (f(x)=up + on(x) group_left(x) down) f(job)',
    'WITH (f(x)=sum by(x)(up)) f({__name__="zone"})',
    'WITH (s=job,f(x)=sum by(x)(up)) f(s)',
    'WITH (x=()) sum by(x)(up)',
    'WITH (x()=()) sum by(x)(up)',
    'with (foo\\-bar(baz) = baz + baz) foo\\-bar((x,y))',
    'WITH (x=(a,b)) x',
    'WITH (f(x)=x+x) f((a,b))',
    'WITH (pair(a,b)=(a,b)) pair(up,down)',
    'WITH (f(x)=sum(x)) f((a,b,))',
    'WITH (x=()) x',
    'WITH (x=up) (x,down)',
    '(up,down) or other',
    '(a,)',
    '()',
    'x == (1,2)',
    '(a, b[5m], 1)',
    'aggr_over_time(("min_over_time","max_over_time"),up[5m])',
    '(a,b)[5m:]',
    'WITH (m=up) {__name__="m" or job="api"}',
    'WITH (m=up) {__name__="m" or __name__="m"}',
    'WITH (m=up{zone="us"}) {__name__="m" or job="api"}',
    'WITH (m=up{zone="us"}) m{__name__="m" or job="api"}',
    'WITH (m=up) {job="api" or __name__="m"}',
    'WITH (m=2) {__name__="m" or __name__="m"}',
    'WITH (m=up{zone="us"}) {__name__="m" or __name__="m"}',
    'WITH (m=up{x="a" or a="b"}) {__name__="m" or __name__="m"}',
    'WITH (m=up) m{__name__="m" or job="b" or __name__="m"}',
    'WITH (f(m)={__name__="m" or job="a"}) f(up{zone="us"})',
    'WITH (m=up, s="api") {job=s or __name__="m"}',
    'WITH (m=up, s={job="api"}) {s or __name__="m"}',
    'WITH (m=up) {__name__="m" or job=~".*"}',
    'WITH (m=up) m{job="x" or __name__="m"}',
    'with (foo = bar) foo{__name__="foo"}',
    'with (foo = bar) {__name__="foo", x="y"}',
    'with (foo(bar) = bar{__name__="bar"}) foo(x)',
    'WITH (x = up) {__name__="x"}',
    'WITH (x=2) {__name__="x"}',
    'WITH (x=2) x{__name__="x"}',
    'WITH (x=2) x{}',
    'WITH (m=up) {__name__="m",job="a" or job="b"}',
    'WITH (m=up) {job="x",__name__="m", __name__="m"}',
    'WITH (m=up) {job="x" or __name__="m",job="y"}',
    'WITH (m=up, s="api") {job=s,__name__="m"}',
    'WITH (m=up[1m]) rate({__name__="m",job="api"})',
    'WITH (f(m)={__name__="m",env="dev"}) f(up)',
    'WITH (x()=up) {__name__="x"}',
    'WITH (x=up) x{__name__="x",job="api" or job="db"}',
    'WITH (m=up) m{}',
    'WITH (m=up) {__name__="m",__name__=~"up"}',
    'WITH (s="a", x\\-y="b", v=up{job=s}) s+x\\-y',
    'sum by (\\u2160)(up)',
    'up{"foo\\-bar"="x"}',
    'up{"caf\\xe9"="x"}',
    'sum by ("foo\\-bar")(up)',
    'WITH (s="a",x\\-y="b") "p"+s+(x\\-y)',
    'WITH (sum(x)=x) \\sum(up)',
    'WITH (SUM(x)=x) \\SUM(up)',
    'WITH (s="a", x\\-y="b") "p" + (s + x\\-y)',
    'WITH (x\\-y="a") "p" + (x\\-y)',
    'WITH (x\\-y="a",s="b") s+x\\-y',
    'WITH (a\\u200bb=up) a\\u200bb',
    'up{`a\\\\b`="x"}',
    'sum by(foo\\-bar)(up)',
    'up + on(foo\\-bar) down',
    'up{"job\\u0041"="x"}',
    'sum by (\\-a) (up)',
    'WITH (s="a",x\\-y="b") "p"+(x\\-y+s)',
    'with (foo\\-bar(baz) = baz + baz) foo\\-bar(x*y)',
    'with (foo\\-bar(baz) = baz + baz) foo\\-bar(x\\*y)',
    'with (foo\\-bar(b\\ az) = b\\ az + b\\ az) foo\\-bar(x\\*y)',
    'WITH (on=up) down or (on[5m:])',
    'WITH (ignoring=up) down + (ignoring)',
    'WITH (group_left=up) down == (group_left{a="b"})',
    'WITH (bool=up) down + (bool)',
    'WITH (group_right=up) down + (group_right)',
    'WITH (f\\-x={a="b"}) up{f\\-x}',
    'WITH (f\\x2dz=up) f\\-z',
    r'WITH (m=up) m{a\"b="q", a\\b="s"}',
    'WITH (f\\q(a)=a) f\\q(up)',
    'WITH (\\1name=up) \\1name',
    'WITH (m\\ a=up) m\\ a{job="api"}',
    'WITH (x\\+y=up) x\\+y + x\\+y',
    'WITH (\\u03bb=up) \\u03bb',
    'WITH (m=up) m + x\\*y',
    '温度',
    'foo.bar',
    'up{foo\\-bar="x"}',
    'up{μ.A="x"}',
    'WITH (标签={job="a"}) up{标签}',
    'WITH (f.oo(x)=x) f.oo(up)',
    'WITH (g.g="x") up{job=g.g}',
    'WITH (λ=up) λ{job="api"}',
    'WITH (a\\\\b=up) a\\\\b',
    'WITH (f\\#xx(s)=s) f\\#xx(up)',
    'WITH (x\\,y=up) x\\,y',
    'WITH (x\\=y=up) x\\=y',
    'WITH (my\\}x=up) my\\}x',
    'WITH (f(音量)=音量) f(温度{区域="华南"})',
    'WITH (on="x") "a"+on',
    'WITH (a\\-b="x") "a"+(a\\-b)',
    'WITH (on="x",s="c") s+(on)',
    'WITH (f("x")=x) f(up)',
    'WITH (f("a-b")=a\\-b) f(up)',
    'with () x',
    'with (ct={job="test"}) a{ct} + ct() + ceil({ct="x"})',
    'with (x() = y+1) x',
    'with (x() = {b="c"}) foo{x}',
    'WITH () up',
    'WITH (m=up) m() + m',
    'WITH (x()=2) vector(x) + vector(x())',
    'WITH (s()="api") up{job=s}',
    'WITH (q()=up) q{a="b"}',
    'WITH (q()=up[1m]) rate(q{job="api"})',
    'WITH (q()=up) q + q()',
    'WITH (q()=up) down',
    'WITH (q=up) (WITH () q())',
    'WITH (f(x)=x()) f(up)',
    'WITH (q()={job="api"},f(x)=up{x}) f(q)',
    'WITH (q()="a") up{job=~q}',
    'with (f(x)=a + on() group_left(a,b) prefix x b) f("bar")',
    'with (f(x)=a + on() group_left(a,b) prefix x+"foo" b) f("bar")',
    'with (f(x)=a + on() group_left(a,b) prefix "foo"+x b) f("bar")',
    'with (f(x)=a + on() group_left(a,b) prefix "foo"+x+"baz" b) f("bar")',
    'with (f(x) = a+on() group_left() prefix x b) f("foo")',
    'with (f(x) = a+on() group_left() prefix x+"bar" b) f("foo")',
    'with (f(x) = a+on() group_left() prefix "bar"+x b) f("foo")',
    'with (f(x,y) = a+on() group_left() prefix y+x b) f("foo","bar")',
    'a + on(job) group_left() prefix "src_" b',
    'a + on(job) group_left(*) prefix "src_" b',
    'a + on() group_left() prefix "" b',
    'a + on() group_left prefix "a"+"b" b',
    'WITH (s="env_") a + ignoring(zone) group_right(job) prefix s b',
    'WITH (s="env_") a + on() group_left(*) prefix s+"_" b',
    'WITH (s="env_",f(x)=up + on(job) group_left(zone) prefix x down) f(s)',
    'WITH (s="env_") a + on() group_left() prefix s (prefix)',
    'a + on(job) group_right() PREFIX "src_" b',
    'WITH (s="b") a + on() group_left() prefix "a"+s + (up + down)',
    'WITH (s="b") a + on() group_left() prefix "a"+s + {job="api"}',
    'a + on(job) group_left(*) b',
    'WITH (fill=up) down or (fill[5m:])',
    'WITH (prefix=up) down + on() group_left() (prefix{zone="eu"}[5m:1m])',
    'WITH (fill_left=up) down or (fill_left[5m:] @ 100)',
    'WITH (m=up[5m:]) m{job="api"}',
    'WITH (m=up[10m:1m] offset 1m) rate(m{job="api"}[5m:1m])',
    'WITH (f(m)=m{job="api"}, g(y)=f(y[10m:1m])) g(up)',
    'WITH (f(m)=m{job="api"}) f(up[5m:30s])',
    'WITH (m=up[:1i]) m{job="api"}',
    'with (f(x)=x{foo="bar",bas="a"}[5m]) f(m[10m] offset 3s)',
    'WITH (m=up[5m], f(x)=x{job="api"}) f(m)',
    'WITH (g(m)=m{job="db"},f(x)=g(x[1m])) f(up)',
    'WITH (m=up[5m]) m{job="api"}',
    'WITH (m=up[10m]) rate(m{job="db"}[5m])',
    'WITH (m=up offset 4m) m{job="api"} offset 1m',
    'WITH (f(x)=x{job="api"}) f(up[5m] offset 30s)',
    'WITH (m=up{a="a" or a="b"}[10m] @ 100) m{x="1"}',
    'WITH (f(x)=x{job="api"}) f(up @ 100 offset 1m)',
    'WITH (f(m)=m{job="api"}, g(x)=f(x @ 123 offset 1m)) g(up)',
    'WITH (f(m)=m{job="api"}, g(x)=f(x offset 1m)) g(up)',
    'with (f(a, b) = m{a, b}) f({a="x", b="y"}, {c="d"})',
    'with (xx={a="x"}, f(a, b) = m{a, b}) f({xx, b="y"}, {c="d"})',
    'with (f(m, x)=m{x}[5m] offset 10m) f(foo, {})',
    'with (f(m, x)=m{x, bar="baz"}[5m] offset 10m) f(foo, {})',
    'WITH ( commonFilters = {job="foo", instance="bar"}, sumRate(m, cf) = sum(rate(m{cf})) by (job, instance), hitRate(hits, misses) = sumRate(hits, commonFilters) / (sumRate(hits, commonFilters) + sumRate(misses, commonFilters)) ) hitRate(cacheHits, cacheMisses)',
    'WITH (pick(filters)=up{filters}) pick({job="api"})',
    'WITH (pick(m,s)=m{s}, wrap(x,y)=pick(x,y)) wrap(up,{zone="eu"})',
    'WITH (f(m,z)=m{z}) f(up, {})',
    'WITH (f(x)=up{x},g(x)=f(x)) g({job="api"})',
    'WITH (x={job="api"},f(x)=up{x}) f(x)',
    'WITH (m=up, f(m,z)=m{z}) f(m,{job="api"})',
    'WITH (f(m,z)=m{z},g(q)=f(q,{job="api"})) g(up offset 5m)',
    'WITH (f(m)=m{job="api"}) f(up)',
    'with (f(x)=x{foo="bar"} offset 5m) f(m offset 10m)',
    'with (f(x)=x{foo="bar"}[5m] offset 10m) f(m{x="y"})',
    'with (f(x)=x{foo="bar"}[5m] offset 10m) f({x="y", foo="bar", foo="bar"})',
    'WITH (f(m)=m{job="api"}) f(up @ 123) + f(down offset 2m)',
    'WITH (f(m)=m{job="api"}) f(up{x="a" or x="b"})',
    'WITH (f(m)=m{job="api"}, g(m)=abs(m)) f(up) + g(abs(up))',
    'WITH (f(m)=m{job="api"} + m{role="db" or role="web"}) f(up)',
    'WITH (m=up, ABS=down) m{x="x"} + abs(a)',
    'WITH (m=up) m{x="x"} + (WITH(ABS=down) abs(a))',
    'WITH (m=up) m{zone="a" or __name__=~"u.+"}',
    'WITH (x = up) x{job="api"}',
    'WITH (foo=bar) foo + foo{a="b"}',
    'WITH (m=up{job="api"}) m{job="worker",zone!~"west.*"}',
    'WITH (x={a="b"}) x{c="d" or q="w",r="t"}',
    'WITH (x={a="b" or c="d"}) x / x{e="f"}',
    'WITH (m=up, f={job="api"}, s="db") m{f,owner=s+"-eu"}',
    'WITH (m=requests_total) sum(rate(m{status=~"5.."}[5m] offset 2m))',
    'WITH (m=up) (WITH (m=down) m{job="db"}) + m{job="api"}',
    'WITH (m=up, pick(s)=m{job=s}) pick("api")',
    'WITH (fill=up) down + (fill{job="db"})',
    'WITH (f={job="api"}) up{f} + down{f}',
    'WITH (f={job="api"}) up{f,zone="eu" or zone="us",f}',
    'WITH (f={job="api"}) {f or __name__="up",job="db"}',
    'WITH (f={job="api"}) up{"f",f="literal",f}',
    'WITH (f={job="api"},g={f,env="prod"}) up{g}[5m] offset 1h',
    'WITH (s="api", f={job=s}) up{f,owner!=s}',
    'WITH (f={job="api"}, pick(s)=up{f,zone=s}) pick("eu")',
    'WITH (f={job="api"}) (WITH (f={job="db"}) up{f}) + down{f}',
    'WITH (x={a="b"}) foo{x,bar="baz" or c="d",x}',
    'WITH (x={a="b"}) foo{x,bar="baz",x or c="d"}',
    'WITH (x={a="b"}) foo{bar="baz",x or c="d"}',
    'WITH (x={a="b",c="d"}) {bar="baz",x or x,c="d",x}',
    'WITH (f={}) up{f}', 'WITH (f={job="api"}) {f}',
    'up{job="a"+"b"}', 'up{job="api" or job="work"+"er"}',
    'WITH (s="api") up{job="prod-"+s,owner!=s+"-dev",app=s+s}',
    'WITH (s="a",t=s+"pi") up{job=t+"-v1" or job=s+"pi"}',
    'WITH (s="ab") up{job=~"["+s+"]",owner!~s+"-.*"}',
    'WITH (f(t)=up{job="test-"+t}) f("api") + f("db")',
    'WITH (s="outer") (WITH (s="inner") up{job=s+"x"}) + down{job="y"+s}',
    'WITH (s="api") up{job=s,env="prod",other!=s}',
    'WITH (s="api") up{job=s or job!=s}', 'WITH (s="api") {job=s,instance="b"}',
    'WITH (rx="a.*") up{job=~rx,source!~rx}',
    'WITH (s="api",t=s) up{job=t}', 'WITH (f(s)=up{job=s}) f("api")',
    'WITH (s="api") (WITH (s="worker") up{job=s}) + down{job=s}',
    'WITH (s="api") up{job=s,instance="a"}[5m]',
    'WITH (s="api") up{job=s,__name__="up"}',
    'WITH (s="api") {job=s,__name__="",__name__="up"}',
    'WITH (s="api") {job=s,"up"}', 'WITH (s="api") {job=s or __name__="up"}',
    'WITH (s="api") {job=s,__name__="up" or job=s,__name__="down"}',
    'WITH (f(s)=up{job=s},prefix(t)=t) f("b"+prefix("c"))',
    'WITH (f(s)=up{job=s},fill(t)=t) f(fill("b")+"c")',
    'WITH (f(s)="a"+s) f(WITH (v="b") v)',
    'WITH (f(s)="a"+s) f(WITH (v="b") v+"c")',
    'WITH (fill(s)=s, f(s)="a"+s) f(fill("b")+"c")',
    'WITH (fill(s)=s) "a" + (fill("b") + "c")',
    'WITH (prefix(s)=s, f(s)="a"+s) f("b"+prefix("c"))',
    'WITH (PREFIX(s)=s, f(s)="a"+s) f("b"+PREFIX("c"))',
    'WITH (prefix(x)=x) up + on(job) prefix(down)',
    'WITH (prefix(x)=x) up + on(job) group_left(zone) (prefix(down))',
    'WITH (f(x)=x) f(up @ start()) + f(down @ end())',
    'WITH (f(abs, x) = x) f(1, up)',
    'WITH (job(x)=x) sum by(job)(job(up))', 'WITH (job(x)=x) job(up) + on(job) down',
    'WITH (fill(x)=x) fill(up) + (fill)', 'WITH (fill(x)=x) "a" + (fill("b"))',
    'WITH (f(x) = x) f(up)', 'WITH (f(x) = rate(x[5m])) f(up) + f(down)',
    'WITH (f() = 2) vector(f())', 'WITH (x=10, f(x)=x+x, y=f(2)) y+x',
    'WITH (f(x,y,)=x+y) f(up,down,)', 'WITH (id(x)=x) rate(id(up[5m]))',
    'WITH (f(x)=x) f(f(up))', 'WITH (f(x)=x,g(y)=f(y)) g(up)',
    'WITH (f(x)=x+1) (WITH (f(x)=f(x)*2) f(up))',
    'WITH (fill(x)=x) up or (fill(down))', 'WITH (f(x)=x) f(up) + f',
    'WITH (f(s)=s+"bar") f("foo")', 'WITH (f(x)=WITH(y=x+1) y) f(2)',
    'WITH (pick(x) = x + sum(up{job="api,)",env="p"})) pick(down)',
    'WITH (x = up) x', 'WiTh (x = y, y = 1, z = x + x,) z + y',
    'WITH (x = up) (WITH (x = x + 1) x) + x', '(WITH (x = up) x)[5m]',
    'WITH (r = up[5m]) rate(r)', 'WITH (s = "api") s',
    'WITH (x = 1, X = 2) x + X', 'WITH (x = up) x[5m]',
    'WITH (r = rate(http_requests_total[5m]), threshold = 10) sum by(job) (r) > threshold',
    'WITH (sum = up) (sum) or down', 'WITH (fill = up) down or (fill)',
    'WITH (fill = up) down or (fill offset 1h)', 'WITH (fill = up) down or (fill @ 100)',
    'WITH (s = "outer") ("a" + (WITH (s = "inner") s)) + s',
]

POSITIVE = WITH_EXPRESSIONS + [
    'sum by(job)(rate(requests_total{status=~"5.."})) > 100',
    'rate(up)', 'increase(up)', 'abs(up,)', 'sum(up,) by(job,)',
    'avg_over_time((a + b)[5m])', 'up[5m:2i]', 'up[:1m]', 'up[:]',
    'up[.5]', 'up[1.5m]', 'up[2m1h]', 'up[1h1h]', 'up[010]',
    'rate(up[0.5m])', 'up offset .5', 'up offset 0.5m',
    'up offset -1h @ end()', 'up @ start() offset 1h', '(up) offset 1h',
    'up @ +1', 'up offset 0', 'up offset 1h - 5',
    '(up @ 100) offset 1h', '(up offset 1h) @ 100', '(up offset 1h) offset 2h',
    '+p offset 0[5m]', '-p offset 0[5m]', '(-p)[5m]',
    '-p offset 1h offset 2h', '-p offset 1h @ 100 @ 200', '(p @ 100)[5m]',
    'a default b if c or d', 'a ifnot b and c', '1 > 2',
    'a + on(job) group_left(zone) b',
    'histogram_quantiles("phi", .5, .9, rate(bucket[5m]))',
    'label_set(up, "team", "core")', 'union(a,b)',
    'sum by(NaN,without)(up)', 'sum by("job")(up)',
    '{}', '{job=~".*"}', 'up{__name__=~"u.*"}', '{"up", job="api"}',
    'up{job="api" or job="worker"}', 'up{or="x" OR or="y",}',
    '{"up" or "down"}', '{__name__="up" or job!="worker"}',
    '{job="api" or "up" or __name__=~"foo.*" or __name__!="down" or __name__=""}',
    '{"up" or "down" or job="worker"}', '{"RU" or __name__="ru"}',
    'up{job="api",zone=~"eu.+" OR job="worker" or or="or",}',
    'rate(up{job="api" or job="worker"}[5m] offset 1h) or other',
    'up # comment\r + ignored', 'up # comment\n + other',
    'up{job=`a\rb`}', 'up{job="a\rb"}', 'up{job="中"}',
    r'up{job="a\"b\\c\n"}', r'label_replace(up, "dst", "$1", "src", `(.*)`) ',
    '010 + 08 + 0_10 + 01_0 + 1_000 + .5e2', 'vector(NaN)', 'vector(-Inf)',
]
# Exercise both enclosing RHS precedence and unary zero-subtraction lowering.
ARITHMETIC = [
    '{}{}{}'.format(left, op, right)
    for left in ('-2', '--2', '(-2)', '2^-2', '+-2')
    for op in ('*', '/', '%', '^')
    for right in ('3', '-3', '3^2')
]
POSITIVE += ['vector(' + text + ')' for text in ARITHMETIC]
# Keyword-shaped metric names must survive normalization as data, including
# case-insensitive modifiers and the prefix position after a join modifier.
POSITIVE += [
    template.format(name=name)
    for word in ('bool', 'on', 'ignoring', 'group_left', 'group_right',
                 'prefix', 'fill', 'fill_left', 'fill_right')
    for name in (word, word.upper())
    for template in ('a + ({name})', 'a + ({name}{{job="api"}} offset 1m)',
                     'a + on(job) group_left(zone) ({name})')
]
# Aggregate names are metrics when disambiguated by parentheses, a matcher or
# an offset; the emitted query must not reinterpret a following word operator.
AGGREGATE_METRICS = ('sum', 'avg', 'count', 'topk', 'count_values', 'quantiles',
                     'topk_avg', 'bottomk_median', 'outliers_mad', 'zscore')
POSITIVE += [
    template.format(name=name)
    for word in AGGREGATE_METRICS
    for name in (word, word.upper())
    for template in ('({name}) or up', '{name}{{job="api"}} or up',
                     '{name} offset 1h or up')
]
POSITIVE += [
    'up{"up"}', '{"up","up"}', 'up{__name__="up"}',
    '{__name__="",__name__="up"}', 'up{__name__=~"down",__name__!="up"}',
    'limit_ratio or up', 'LIMIT_RATIO and up',
    'RATE(up[5m])', 'RaTe(up)', 'LaBeL_SeT(UP, "label", "MiXeD")',
    'HISTOGRAM_QUANTILES("phi", .5, .9, RATE(bucket[5m]))',
]
SET_OPERATORS = ('and', 'or', 'unless', 'default', 'if', 'ifnot')
FILL_NAMES = tuple(name for word in ('fill', 'fill_left', 'fill_right')
                   for name in (word, word.upper()))
POSITIVE += ['up {} ({})'.format(op, name) for op in SET_OPERATORS for name in FILL_NAMES]
NEGATIVE = [
    'WITH (keys=((job),zone), f(x)=sum by(x)(up)) f(keys)',
    'WITH (x=(())) sum by(x)(up)',
    'WITH (keys=((job)), f(x)=sum by(x)(up)) f(keys)',
    'WITH (keys=((job,zone)), f(x)=sum by(x)(up)) f(keys)',
    'WITH (x=up{job="api"}) sum by(x)(up)',
    'WITH (f(x)=sum by(x)(up)) f("job")',
    'WITH (f(x)=sum by(x)(up)) f(1)',
    'WITH (f(x)=sum by(x)(up)) f(abs(up))',
    'WITH (f(x)=sum by(x)(up)) f(up[1m])',
    'WITH (x=(up,abs(foo))) sum by(x)(up)',
    'WITH (f(x)=sum by(x)(up)) f((up,down{job="api"}))',
    'WITH (f(x)=sum by(x)(m)) f(((job)))',
    'WITH (f(x)=sum by(x)(m)) f(((a),b))',
    'WITH (f(x)=sum by(x)(m)) f(((a,b)))',
    '(,a)',
    '(a,,b)',
    '(a b)',
    'WITH (x=(a,,)) x',
    'WITH (f(x)=x{job="api"}) f((a,b))',
    'WITH (m=down) up{__name__="m"}',
    'WITH (a=up,b=down) a{__name__="b"}',
    'WITH (m=up) {__name__="m",__name__="x"}',
    'WITH (m=abs(up)) {__name__="m",job="db"}',
    'up{job="foo\\-bar"}',
    '"foo\\-bar"',
    'WITH (x\\-y="a") "p" + x\\-y',
    'WITH (a\\\u200bb=up) a\\\u200bb',
    'WITH (x=1,\\x78=2) x',
    'WITH (f(a,\\x61)=a) f(up,down)',
    'WITH (bad\\x=up) bad',
    'WITH (bad\\u1=up) bad',
    'WITH (f\\-x="a") up{job=f\\-x}',
    'WITH (bad\\',
    'WITH (bad\\xZZ=up) bad',
    'WITH (a\\-b="y") "x"+a\\-b',
    'WITH (f("foo",foo)=x) f(up,down)',
    'WITH ()',
    'WITH (x()=1) x(2)',
    'WITH (x=1) x(1)',
    'WITH (x()=abs(up)) x{a="b"}',
    'WITH (s()=2) up{job=s}',
    'WITH (f(x)=x(1)) f(up)',
    'a + on() group_left() prefix p b',
    'a + on() group_left() prefix 42 b',
    'a + on() group_left() prefix ("x") b',
    'WITH (p=up) a + on() group_left() prefix p b',
    'WITH (f(x)=a + on() group_left(job) prefix x b) f(3)',
    'WITH (s="p") a + on() group_left(*) prefix s+missing b',
    'WITH (s="p") a + on() group_left(*) prefix s+ b',
    'a + on() group_right(a,*) prefix "p" b',
    'WITH (s="b") a + on() group_left() prefix "a"+s (up)',
    'WITH (s="b") a + on() group_left() prefix "a"+s {job="api"}',
    'WITH (m=up[5m],f(x)=x{a="b"}) f((m))',
    'WITH (q=up[5m],f(x)=x{a="b"},g(y)=f((y))) g(q)',
    'WITH (m=(up)[1m:]) m{job="api"}',
    'WITH (f(m)=m{job="api"}) f((up)[1m:1s])',
    'WITH (f(m)=m{job="api"}, g(y)=f(y[1m:1s])) g(up offset 1h)',
    'WITH (m=up[5m], f(x)=x{job="api"}) f(m offset 2h)',
    'WITH (g(m)=m{job="db"},f(x)=g(x[1m])) f(up offset 2m)',
    'WITH (f(m)=m{x="y"}) f((up)[1m])',
    'WITH (m=(up)[10m]) m{a="z"}',
    'WITH (m=abs(up)[10m]) m{a="z"}',
    'WITH (m=up{a="1" or a="2"}[10m]) m{b="x" or b="y"}',
    'WITH (f(m)=m{x="y"}) f((up[10m]))',
    'WITH (f(m)=m{x="y"}) f((up offset 2m) offset 1m)',
    'WITH (f(m)=m{job="api"}, g(x)=f(x offset 1m)) g(up offset 5m)',
    'WITH (f(m)=m{job="api"}, g(x)=f(x @ 123)) g(up offset 5m)',
    'WITH (f(m)=m{job="api"}, g(x)=f(x offset 1m), h(y)=g(y)) h(up @ 100)',
    'WITH (f(m)=m{job="api"}, g(x)=f(x) + f(x offset 1m)) g(up @ 100)',
    'WITH (f(m)=m{job="api"}, g(x)=f(x offset 1m),h(y)=g(y offset 4m)) h(up)',
    'WITH (f(x)=up{x},z=+({job="a"})) f(z)',
    'WITH (pick(x)=up{x}) pick(up)',
    'WITH (pick(x)=up{x}) pick(({x="y"}))',
    'WITH (pick(x)=up{x}) pick({job="a" or job="b"})',
    'WITH (pick(x)=up{x}) pick({a="b"}) + pick(abs(up))',
    'WITH (f(m,z)=m{z}, g(m,z)=f(m,z)) g(up,down)',
    'WITH (f(x)=up{x},g(x)=f((x))) g({job="api"})',
    'WITH (f(x)=up{x},z={job="api"}) f((z))',
    'WITH (f(x)=up{x},z=({job="api"})) f(z)',
    'WITH (f(m,z)=m{z}) f(up, {job="db"} offset 3m)',
    'WITH (f(m)=m{job="api"}) f(up) + f(abs(up))',
    'WITH (f(m)=m{job="api"}) f((up))',
    'WITH (f(m)=m{job="api"}) f(+(up))',
    'WITH (f(m)=m{job="api"}) f((up) offset 1m)',
    'WITH (f(m)=m{job="api"}) f(1)',
    'WITH (f(m)=m{x="a" or x="b"} + m{z="c"}) f(up{a="x" or a="y"})',
    'WITH (m=up{a="b" or a="c"}) m{x="y" or x="z"}',
    'WITH (m={}) m{x="y" or x="z"}',
    'WITH (m=rate(up[5m])) m{job="api"}',
    'WITH (m=(up)) m{job="api"}',
    'WITH (m=up) m{__name__="down"}',
    'up{missing}', 'WITH (f=down) up{f}', 'WITH (f=1) up{f}',
    'WITH (f={job="api" or job="db"}) up{f}', 'WITH (f=({job="api"})) up{f}',
    'WITH (f={__name__="up"}) up{f}', 'WITH (f={job="api"}) up{f + f}',
    'up{job="api"+}', 'up{job="api"+1}', 'up{job="api"+("db")}',
    'up{job="api"+unknown}', 'WITH (s=1) up{job="x"+s}',
    'WITH (s="ab") up{job=~"["+s}', 'WITH (s=("a")) up{job="x"+s}',
    'WITH (f(x,x)=x) f(1)', 'WITH (f(x)=x) f()', 'WITH (f(x)=x) f(up,down)',
    'WITH (f(x)=x + ) f(up)', 'WITH (f(x)=f(x)) f(up)', 'WITH (f(x)=g(x),g(x)=x) f(up)',
    'WITH (s=1) up{job=s}', 'WITH (s="[") up{job!~s}', 'WITH (f(s)=up{job=s}) f(1)',
    'WITH (s="api") up{job=unknown}',
    'WITH (s="api") up{job=s,__name__="down"}',
    'WITH (s="api") {job=s,__name__="up",__name__=""}',
    'WITH (s=("api")) up{job=s}', 'WITH (s=("api"),t=s) up{job=t}',
    'WITH (f(s)=up{job=s}) f(("api"))', 'WITH (f(s)=up{job=s}) f("api") + f(("db"))',
    'WITH (f(abs, x) = x) f(1, abs(up))',
    'WITH (f(abs, x) = x, a=abs(up)) f(1, a)',
    'WITH (f(job, x) = x) f(1, sum by(job)(up))',
    'WITH (a=sum by(job)(up), f(job, x) = x) f(1, a)',
    'WITH (f(job, x) = x) f(1, up + on(job) down)',
    'WITH (x = up, x = down) x', 'WITH (x = ) x', 'WITH (x=up)', 'WITH (x up) x',
    'WITH (sum=up) sum or x', 'WITH (x=up) x[5m][5m]',
    '', 'up + @', 'up{job=api}', 'abs(up', 'a + bool b',
    'up @ 1 @ 2', 'up offset 1h[5m]', 'up[5m][1m]', 'up offset +1h',
    'a + fill(+1) b', '1e1_0', 'up[1+2]', 'up[step()]',
    'up{job="bad\\q"}', 'a + on(job) on(zone) b',
    '-a*b[5m][1m]', '+a*b[5m][1m]', '-a*b offset 1h offset 2h',
    'rate(up[.5m])', 'up offset .5m', 'up[1h.5m]', 'up[1h:.5m]',
    'up{__name__="down"}', '{__name__="up",__name__="down"}',
    '{"up",__name__="down"}', '{__name__="up","down"}', 'up{"down"}',
    '{__name__="up",__name__=""}',
    'up{or job="x"}', 'up{job="x" or }', 'up{job="x" or or job="y"}',
    'up{job="x", or job="y"}', 'up{job="x" or ,job="y"}',
    'up{job="x" or __name__="down"}', '{"up" or "down",__name__="other"}',
]
for name in ('ru', 'ttf', 'range_median', 'alias'):
    NEGATIVE.append('{"' + name + '" or "down"}')
    POSITIVE.append('{__name__="' + name + '" or "down"}')
NEGATIVE += [name + ' or up' for word in AGGREGATE_METRICS for name in (word, word.upper())]
NEGATIVE += ['up {} {} {}'.format(op, matching, name)
             for op in SET_OPERATORS for name in FILL_NAMES for matching in ('', 'on(job)')]
NEGATIVE += ['up {} on(job) group_left(zone) {}'.format(op, name)
             for op in ('+', '*', '==') for name in ('prefix', 'PREFIX')]
UNSUPPORTED = [
    'WITH (m=up) {__name__="m",job="a" or __name__="n",job="b"}',
    'WITH (m={}) m{job="api"}',
    'WITH (m=up,a=m) a{job="api"}',
    'WITH (f={job="api"},g=f) up{g}', 'WITH (f={__name__=~"u.*"}) up{f}',
    'WITH (f(x) = x) f(up) + f(2)', 'WITH (f(x) = x) up',
    'WITH (s = "api") {__name__=s}',
    'WITH (f(s)=up{job=~s+"x"}) f("a")', 'WITH (s="x",t=s) up{job!~"x"+t}',
    'WITH (f(s)=up{job=~s}) f("a.*")', 'WITH (s="api",t=s) up{job!~t}',
    'WITH (start = 123) up @ START()', 'WITH (END = 123) up @ END()',
    'a + fill_left(0) fill_right(-1) b',
    'up{__name__="u"+"p"}', 'abs(up) keep_metric_names', 'sum(up) limit 1',
    'up offset 1h-5m', 'up @ (end()-1)', '1m', '1MiB', '0x1E+2',
    'up[$__interval]',
    'up @ +1700000000 offset 1h', 'up @ -1 offset 1h', 'up @ +1[5m]',
]


# VM can resolve these names again while substituting an argument. A typed
# tree must reject the ambiguous capture before it can emit a different query.
CAPTURES = [
    'WITH (a=ABS(up), abs(x)=down, f(y)=y) f(a) + abs(up)',
    'WITH (a=ABS(up), ABS(x)=down, f(y)=y) f(a) + ABS(up)',
    'WITH (f(start,x)=x) f(1, up @ start())',
    'WITH (f(end,x)=x) f(1, up @ end())',
    'WITH (a=up @ START(), start()=1, f(y)=y) f(a) + start()',
]


def oracle(texts, env):
    result = subprocess.run(
        ['go', 'run', '-mod=readonly', '.', '-json'],
        cwd=ROOT / 'tests/conformance/metricsql', env=env,
        input=json.dumps(texts), text=True, encoding='utf-8',
        capture_output=True, check=True,
    )
    rows = json.loads(result.stdout)
    assert len(rows) == len(texts), 'upstream parser response count differs'
    return rows


def check(env):
    sources = POSITIVE + NEGATIVE + UNSUPPORTED + CAPTURES
    upstream = oracle(sources, env)
    results = native(sources, mode='metricsql')
    normalized = []
    failures = []
    for index, (source, reference, result) in enumerate(zip(sources, upstream, results)):
        status, kind, value = result
        if index < len(POSITIVE):
            if not (reference['ok'] and status == 'ok'):
                failures.append((source, reference, result))
                continue
            normalized.append((source, value, reference))
        elif index < len(POSITIVE) + len(NEGATIVE):
            if not (not reference['ok'] and status == 'err'):
                failures.append((source, reference, result))
        else:
            expected = 'Validation' if source in CAPTURES else 'Unsupported'
            if not (reference['ok'] and (status, kind) == ('err', expected)):
                failures.append((source, reference, result))
    rendered = oracle([text for _, text, _ in normalized], env)
    for (source, text, reference), result in zip(normalized, rendered):
        if not result['ok']:
            failures.append((source, text, result))
        elif source in WITH_EXPRESSIONS and result['expanded'] != reference['expanded']:
            failures.append((source, text, reference['expanded'], result['expanded']))
    assert not failures, failures
    print('Native MetricsQL parsing: {} valid roundtrips, {} invalid, {} unsupported, {} capture witnesses.'.format(
        len(POSITIVE), len(NEGATIVE), len(UNSUPPORTED), len(CAPTURES)))


def check_results(client, start, report, compare):
    """Real VM evaluation: original and normalized text plus fixed-value cases."""
    from metricraft import QueryBuilder as Q
    cases = [
        ('WITH (m=mc_temperature) sum({__name__="m",job="worker"})', [({}, 10)]),
        ('WITH (s()={job="api"}) sum(mc_temperature{s})', [({}, 30)]),
        ('WITH (m=mc_requests_total[5m]) sum(rate(m{status="500",job="api"}))', [({}, 2)]),
        ('WITH (pick(m, tags)=m{tags}) sum(pick(mc_temperature,{job="api"}))', [({}, 30)]),
        ('WITH (pick(m)=m{job="api"}) sum(pick(mc_temperature))', [({}, 30)]),
        ('WITH (m=mc_temperature{job="api"}) sum(m{instance="b"})', [({}, 20)]),
        ('WITH (m=mc_requests_total) sum(rate(m{status="500",job="api"}[5m]))', [({}, 2)]),
        ('WITH (f={job="api"}) sum(mc_temperature{f,instance="b"})', [({}, 20)]),
        ('WITH (f={job="api"}) sum(rate(mc_requests_total{f,status="500"}[5m]))', [({}, 2)]),
        ('WITH (s="pi") sum(mc_temperature{job="a"+s})', [({}, 30)]),
        ('WITH (s="work") sum(mc_temperature{job=~s+"er"})', [({}, 10)]),
        ('WITH (s="api") sum(mc_temperature{job=s})', [({}, 30)]),
        ('WITH (rx="a.*") sum(mc_temperature{job!~rx})', [({}, 10)]),
        ('WITH (f(s)=mc_temperature{job!=s}) sum(f("worker"))', [({}, 30)]),
        ('WITH (scale(x, n) = x * n) sum(scale(mc_temperature, 2))', [({}, 80)]),
        ('WITH (x = 10, add(x, y) = x + y) vector(add(2, x))', [({}, 12)]),
        ('WITH (f(x) = x * 2, g(x) = f(x) + 1) vector(g(4))', [({}, 9)]),
        ('WITH (m = mc_temperature, total = sum(m)) total + total', [({}, 80)]),
        ('WITH (m = mc_temperature) (WITH (m = m * 2) sum(m)) + sum(m)', [({}, 120)]),
        ('(WITH (mc_temperature = vector(7)) sum(mc_temperature)) + sum(mc_temperature)', [({}, 47)]),
        ('sum by(job)(rate(mc_requests_total))', [({'job': 'api'}, 15), ({'job': 'worker'}, 3)]),
        ('mc_missing default sum(mc_temperature)', [({}, 40)]),
        ('sum(mc_temperature) if mc_missing', []),
        ('sum(mc_temperature) ifnot mc_missing', [({}, 40)]),
        ('sum(mc_temperature offset 2m)', [({}, 34)]),
        ('sum(mc_temperature @ {})'.format(start + 7 * 60), [({}, 31)]),
        ('sum((mc_temperature @ {}) offset 2m)'.format(start + 7 * 60), [({}, 31)]),
        ('sum((mc_temperature offset 1m) offset 1m)', [({}, 34)]),
        ('sum(mc_temperature{job=~"a.*"}) > 25', [({}, 30)]),
        ('sum by(job)(mc_temperature{job="api",instance="b" or job="worker"})',
         [({'job': 'api'}, 20), ({'job': 'worker'}, 10)]),
        ('sum({__name__="mc_temperature",instance="b" or job="worker"})', [({}, 30)]),
        ('vector(1 > 2)', []),
        ('vector(-2^2)', [({}, -4)]),
        ('vector(2^-2*3)', [({}, .75)]),
        ('vector(2^-2^2)', [({}, .0625)]),
        ('vector(010 + 08 + 1_000)', [({}, 1016)]),
        ('vector(0_10 + 01_0)', [({}, 18)]),
    ]
    cases += [('vector(' + text + ')', None) for text in ARITHMETIC]
    for source, expected in cases:
        text = Q.parse(source, 'metricsql').build('metricsql')
        # The fixture grid is one minute. Pin implicit subquery resolution too;
        # VM's default five-minute step makes nested rollups align elsewhere.
        row = {'mode': 'metricsql', 'name': 'parsed_' + source, 'query': text,
               'original': source, 'step': '60s', 'expected': expected, 'status': 'failed'}
        report['cases'].append(row)
        before = client.query(source, time=start + 600, step='60s')
        after = client.query(text, time=start + 600, step='60s')
        row.update(original_actual=before.data, actual=after.data)
        if expected is not None:
            compare(before, expected, start + 600)
            compare(after, expected, start + 600)
        assert before.is_success and after.is_success, (source, before, after)
        assert before.data == after.data, (source, text, before.data, after.data)
        row['status'] = 'passed'
