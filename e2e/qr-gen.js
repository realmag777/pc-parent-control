const QR = require('/src/server/panel/qr.js');
const fs = require('fs');
const cases = {
  short: ['hello', 'M'],
  otpauth: ['otpauth://totp/PC%20Parent%20Control:parent?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=PC%20Parent%20Control&algorithm=SHA1&digits=6&period=30', 'M'],
  cyrillic: ['Привет, это код родителя 4821', 'Q'],
  long: ['x'.repeat(40) + '0123456789'.repeat(30), 'L'],
  v7: ['https://kids.example.com/'.repeat(6), 'H'],
};
for (const [name, [text, ecl]] of Object.entries(cases)) {
  const q = QR.encode(text, ecl);
  fs.writeFileSync(`/out/${name}.pbm`, QR.toPbm(q, 4, 4));
  fs.writeFileSync(`/out/${name}.txt`, text);
  console.log(name, 'version', q.version, 'ecl', ecl);
}
