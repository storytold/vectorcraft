import json
import os
import pathlib
import subprocess
import sys

app = pathlib.Path(sys.argv[1]).resolve()
root = pathlib.Path(sys.argv[2]).resolve()
root.mkdir()
contents = b'0.1 0.3 0.9 rg 12 30 100 80 re f\n'
objects = [
    b'<< /Type /Catalog /Pages 2 0 R >>',
    b'<< /Type /Pages /Count 1 /Kids [3 0 R] >>',
    b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> /Contents 4 0 R >>',
    b'<< /Length %d >>\nstream\n' % len(contents) + contents + b'endstream',
]
fixture = bytearray(b'%PDF-1.4\n')
offsets = []
for index, data in enumerate(objects, 1):
    offsets.append(len(fixture))
    fixture += f'{index} 0 obj\n'.encode() + data + b'\nendobj\n'
xref = len(fixture)
fixture += b'xref\n0 5\n0000000000 65535 f \n'
for offset in offsets:
    fixture += f'{offset:010} 00000 n \n'.encode()
fixture += f'trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n'.encode()
pdf = root / 'source.pdf'
pdf.write_bytes(fixture)

for mode in ('service', 'shared'):
    child_report = root / f'{mode}-child.jsonl'
    env = dict(os.environ, VECTOR_PRINT_OBSERVATION_FIXTURE=str(child_report))
    complete = subprocess.run([app, '--qa-vector-print-receipt', mode, pdf], env=env, capture_output=True, timeout=60)
    (root / f'{mode}-parent.json').write_bytes(complete.stdout)
    (root / f'{mode}-stderr.txt').write_bytes(complete.stderr)
    assert complete.returncode == 0, (mode, complete.returncode, complete.stderr)
    response = json.loads(complete.stdout)
    error = response['result']['Err']
    assert 'queue job 731' in error and 'process exit 0xc0000005' in error and 'final outcome is unknown' in error, error
    receipts = [json.loads(line) for line in child_report.read_text(encoding='utf-8').splitlines()]
    child, = receipts
    assert child['pid'] != response['parent'], child
    assert child['options'] == [['media', 'QA.NamedForm']], child
    assert child['copies'] == 1 and child['collate'] and child['duplexDefault'] and child['exact'], child
    assert child['pdfBytes'] == len(fixture), child
    print(f'{mode}: app survived, observed job 731 preserved, native exit 0xc0000005 retained, exactly one helper')
