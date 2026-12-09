#!/bin/sh
# Rebuilds probe3 from source, patches Owner.class so that Owner.direct() invokestatics the
# javac-made private synthetic lambda donor, proves instruction attribution from `javap -c`,
# checks the frozen bytes in v8/ are byte-identical, and runs the Driver with -Xverify:all.
set -eu
set -o pipefail 2>/dev/null || true
fixture_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
temp_dir=$(mktemp -d "${TMPDIR:-/tmp}/jarde-p3-lambda-direct-alias.XXXXXX")
trap 'python3 -c "import shutil,sys; shutil.rmtree(sys.argv[1])" "$temp_dir"' EXIT HUP INT TERM
mkdir -p "$temp_dir/classes"

javac --release 8 -g -d "$temp_dir/classes" "$fixture_dir"/Owner.java "$fixture_dir"/Other.java "$fixture_dir"/Op.java 2>/dev/null
javac --release 8 -g -cp "$temp_dir/classes" -d "$temp_dir/classes" "$fixture_dir"/Driver.java 2>/dev/null

python3 "$fixture_dir/tools/patch_class.py" "$temp_dir/classes/probe3/Owner.class" \
  retarget-ref probe3/Owner directTarget '(II)I' 'lambda$build$0' \
  delete-method directTarget '(II)I' \
  expect-use-in-method probe3/Owner 'lambda$build$0' '(II)I' direct

# Instruction attribution from real javap disassembly (not a byte-pattern scan).
javap -classpath "$temp_dir/classes" -p -c -s -l probe3.Owner probe3.Other probe3.Op > "$temp_dir/javap.txt"
javap -v -p -classpath "$temp_dir/classes" probe3.Owner > "$temp_dir/javap-v.txt"
python3 - "$temp_dir/javap.txt" "$temp_dir/javap-v.txt" <<'PY'
import re, sys
text, vtext = open(sys.argv[1]).read(), open(sys.argv[2]).read()
method = None
hits = []
for line in text.splitlines():
    if re.match(r'^  \S.*\);\s*$', line) or re.match(r'^  \S.*;\s*$', line):
        method = line.strip()
    m = re.match(r'^\s+(\d+): (invokestatic|invokedynamic)\s+#(\d+)(.*)$', line)
    if m:
        hits.append((method, int(m.group(1)), m.group(2), m.group(4).strip()))
def one(pred, what):
    found = [h for h in hits if pred(h)]
    assert len(found) == 1, '%s: %r' % (what, found)
    return found[0]
direct = one(lambda h: h[2] == 'invokestatic' and h[3].startswith('// Method lambda$build$0:(II)I'),
             'the only same-class invokestatic of lambda$build$0(II)I')
assert direct[0].startswith('static int direct(int, int);'), direct
print('javap: direct invokestatic -> lambda$build$0:(II)I at BCI %d in %s' % (direct[1], direct[0]))
indy = one(lambda h: h[2] == 'invokedynamic', 'the only invokedynamic')
assert indy[0].startswith('static probe3.Op build(int);'), indy
print('javap: indy at BCI %d in %s %s' % (indy[1], indy[0], indy[3]))
bs = re.findall(r'^\s+#+\d+ REF_invokeStatic probe3/Owner\.lambda\$build\$0:\(II\)I$', vtext, re.M)
assert len(bs) == 1, bs
print('javap -v: BootstrapMethods impl handle %s' % bs[0].strip())
others = [h for h in hits if h[2] == 'invokestatic' and 'lambda$build$0' in h[3] and h is not direct]
assert [h[3] for h in others] == ['// Method lambda$build$0:(JJ)J', '// Method probe3/Other.lambda$build$0:(II)I'], others
for h in others:
    print('javap: control %s at BCI %d in %s' % (h[3], h[1], h[0]))
assert 'directTarget' not in text, 'directTarget still present in javap output'
PY

for c in Owner Other Op; do
  if cmp -s "$temp_dir/classes/probe3/$c.class" "$fixture_dir/v8/probe3/$c.class"; then
    echo "frozen v8/probe3/$c.class: identical to rebuild"
  else
    echo "frozen v8/probe3/$c.class: DIFFERS from rebuild" >&2; exit 1
  fi
done

java -Xverify:all -cp "$temp_dir/classes" probe3.Driver
