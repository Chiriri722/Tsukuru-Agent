const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');
const yaml = require('js-yaml');
const iconv = require('iconv-lite');
const encoding = require('encoding-japanese');
const { loadRustAddon } = require('../../scripts/load-rust-addon');
const edtool = require('../../.build/app/src/js/rpgmv/edtool');
const media = require('../../.build/app/src/js/rpgmv/fileCrypto');
const fonts = require('../../.build/app/src/js/rpgmv/fontService');
const themes = require('../../.build/app/src/js/rpgmv/styles').default;
const context = require('../../.build/app/src/core/context');
const { CapturingProgressSink, CapturingLogger } = require('../../.build/app/src/core/sinks');

const native = loadRustAddon('engine-napi-rs');
function value(response) {
  const result = JSON.parse(response);
  assert.equal(result.ok, true, JSON.stringify(result.error));
  return result.value;
}
function temp(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rpg-formats-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

test('Rust RPG extracted data interoperates with Node through compression and nested historical wrappers', t => {
  const root = temp(t);
  const file = path.join(root, '.extracteddata');
  for (const relative of [
    'cli-asar-translation-pack.out/out-asar-pack/.extracteddata',
    'cli-rpgmv-extract.out/rust/record-fixtures/rpgmv-loose/www/data/.extracteddata',
  ]) {
    const recorded = fs.readFileSync(path.join(__dirname, '../../rust/app-cases', relative));
    const { dat } = JSON.parse(zlib.inflateSync(recorded));
    value(native.rpgWriteMapping(root, JSON.stringify(dat)));
    assert.deepEqual(fs.readFileSync(file), recorded);
  }
  // Exercise dictionary slides and stored/dynamic block selection with a realistic
  // mixture of repeated messages and unique IDs. Pack manifests hash compressed bytes.
  let seed = 17;
  const longer = { main: {} };
  for (let i = 0; i < 3500; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    longer.main['Map' + i + '.json'] = { text: '会話 한글 😀', event: i % 77, id: seed.toString(36) };
  }
  assert.deepEqual(native.rpgSerializeMapping(JSON.stringify(longer)), edtool.serialize(longer));
  for (const mapping of [{ main: {} }, {
    main: { 'Map001.json': { text: '한글😀', cmd: [401, 101] }, '日本': { '2': 1e-8, '1': -0 } },
  }]) {
    value(native.rpgWriteMapping(root, JSON.stringify(mapping)));
    const bytes = fs.readFileSync(file);
    assert.deepEqual(zlib.inflateSync(bytes), zlib.inflateSync(edtool.serialize(mapping)));
    assert.deepEqual(edtool.read(root), JSON.parse(JSON.stringify(mapping)));
    let wrapped = mapping;
    for (let i = 0; i < 16; i++) wrapped = { dat: wrapped };
    fs.writeFileSync(file, zlib.deflateSync(Buffer.from('\ufeff' + JSON.stringify(wrapped))));
    assert.deepEqual(value(native.rpgReadMapping(file)), edtool.read(root));
    fs.writeFileSync(file, zlib.deflateSync(JSON.stringify({ dat: wrapped })));
    assert.equal(JSON.parse(native.rpgReadMapping(file)).error.code, 'E_MAPPING_CORRUPT');
    assert.throws(() => edtool.read(root), { code: 'E_MAPPING_CORRUPT' });
  }
  fs.writeFileSync(file, edtool.serialize({main:{}}).subarray(0, -2));
  assert.equal(JSON.parse(native.rpgReadMapping(file)).error.code, 'E_MAPPING_CORRUPT');
});

test('Rust RPG YAML matches js-yaml on mapping order, multiline text, scalar quoting and folded lines', () => {
  const scalars = [
    '', '<message>', 'yes', 'Yes', 'NULL', 'yes?', 'false', '~', '0x1', '+03', '000',
    '1_000', '9:10', '0b1010', '.Inf', '<', '<<', '2026-12-09', '1200-01-02T03:04:05Z',
    'good#1', 'a # comment', 'with: space', 'hi:', '\t"\n\\', '\0\u0085\u00a0\u2028\ufeff',
    'a\nb', '\n', '\n\n', '\n  start\nend\n\n', 'long title '.repeat(25) + 'end',
    '🧀 '.repeat(90) + '\nfolded two', 'Japanese日本語'.repeat(14), '\na\n' + 'word '.repeat(45),
    42, null, false, 1e-8, 1e21, [1,2], {}, [],
  ];
  const document = Object.fromEntries(scalars.map((s,i) => [String(i) + ':label', s]));
  const cases = [scalars, { outer: [document, [' x ', ['a', false]]] }, { 'a\nkey': '空', 'yes': 'y', '9': '10' }];
  for (const data of cases) {
    const script = yaml.dump(data);
    assert.equal(value(native.rpgDumpYaml(JSON.stringify(data))), script);
    assert.deepEqual(value(native.rpgLoadYaml(script)), data);
  }
  const input = "base: &root {x: 10, lang: ko}\ncopy:\n  <<: *root\n  x: 32\n" +
    "date: 2021-09-03\nquoted: '2021-09-03'\nsigned: -0x1A\nfalseText: yes\n";
  assert.deepEqual(value(native.rpgLoadYaml(input)), JSON.parse(JSON.stringify(yaml.load(input))));
  for (const script of [
    '!!map {bin: !!binary AQID/w==, list: !!seq [], set: !!set {a: null, b: null}}',
    '!!omap [{a: b}, {c: d}]', '!!pairs [{a: 1}, {a: 2}]', '! true',
    '!<tag:yaml.org,2002:str> 1', '!!int -0x1a', '!!float .nan', '!!seq',
    "source: &base {x: 8}\ncopy: {!!merge '<<': *base}",
  ]) {
    assert.deepEqual(value(native.rpgLoadYaml(script)), JSON.parse(JSON.stringify(yaml.load(script))));
  }
  for (const bad of ['a: 1\na: 2', '---\na\n---\nb', 'a: !unsupported tag', '!!int 1.3',
    '!!null .nan', '!!merge hi', '!!set {a: 3}', '!!omap [{a: b}, {a: c}]']) {
    assert.throws(() => yaml.load(bad));
    assert.equal(JSON.parse(native.rpgLoadYaml(bad)).ok, false);
  }
});

test('Rust RPG external-message field detection matches the legacy Japanese converter', () => {
  for (const input of [
    Buffer.from('UTF-8 日本語😀'), Buffer.from('abc'), Buffer.alloc(0),
    iconv.encode('こんにちは世界です', 'shift_jis'), iconv.encode('メッセージを表示します', 'euc-jp'),
    Buffer.from(encoding.convert('日本語', {to:'JIS', from:'UNICODE', type:'array'})),
    iconv.encode('NPC: 日本語', 'utf16le'), iconv.encode('会話 🇯🇵', 'utf16-be', {addBOM:true}),
    ...['8790','eef9','fa40','8fa2b7','adf0','817f','8280','8080','8ea1','1b284a5c7e','1b242844222f'].map(hex => Buffer.from(hex, 'hex')),
  ]) {
    const expected = new TextDecoder().decode(new Uint8Array(encoding.convert(input, 'UTF8', 'AUTO')));
    assert.equal(native.rpgDecodeExternalText(input), expected);
  }
});

test('Rust and Node round-trip MV/MZ image and audio payloads, reject corrupt headers before replacing output', async t => {
  const dir = temp(t);
  const runNode = fn => context.withOperationContext(context.createOperationContext(
    new CapturingProgressSink(), new CapturingLogger()), fn);
  const key = '00112233445566778899aabbccddeeff';
  const payload = Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'), Buffer.from('synthetic media data!')]);
  for (const mv of [true,false]) {
    const game = path.join(dir,mv?'www':'mz');
    const data = path.join(game,'data');
    fs.mkdirSync(data, {recursive:true});
    fs.writeFileSync(path.join(data,'System.json'), JSON.stringify({encryptionKey:key}));
    for (const [kind, ext, encrypted] of [['img','.png', mv?'.rpgmvp':'.png_'], ['audio','.ogg',mv?'.rpgmvo':'.ogg_']]) {
      const extracted = path.join(data,'Extract_'+kind,'sub');
      fs.mkdirSync(extracted,{recursive:true});
      for (const [name,input] of [['source',payload],['short',Buffer.from([2,5,9])]]) {
        fs.writeFileSync(path.join(extracted,name+ext),input);
      }
      const nodeRoot=path.join(data,'n'), rustRoot=path.join(data,'r');
      if (!mv) {
        for (const output of [nodeRoot,rustRoot]) {
          fs.mkdirSync(path.join(output,kind,'sub'),{recursive:true});
          fs.writeFileSync(path.join(output,kind,'sub',kind==='img'?'source.rpgmvp':'source.rpgmvo'), 'old alias');
        }
      }
      await runNode(() => media.EncryptDir(data,kind,false,nodeRoot));
      value(native.rpgEncryptDir(data,kind,false,rustRoot));
      for (const name of fs.readdirSync(path.join(nodeRoot,kind,'sub'))) {
        assert.deepEqual(fs.readFileSync(path.join(rustRoot,kind,'sub',name)),fs.readFileSync(path.join(nodeRoot,kind,'sub',name)));
      }
      fs.cpSync(path.join(nodeRoot,kind),path.join(game,kind),{recursive:true});
      const outN=path.join(data,'out-node'),outR=path.join(data,'out-rust');
      await runNode(() => media.DecryptDir(data,kind,outN));
      value(native.rpgDecryptDir(data,kind,outR));
      assert.deepEqual(fs.readFileSync(path.join(outR,'sub','source'+ext)),payload);
      assert.deepEqual(fs.readFileSync(path.join(outR,'sub','short'+ext)),fs.readFileSync(path.join(outN,'sub','short'+ext)));
      fs.writeFileSync(path.join(game,kind,'sub','broken'+encrypted),Buffer.from([0,1]));
      assert.equal(JSON.parse(native.rpgDecryptDir(data,kind,outR)).error.code,'E_MAPPING_CORRUPT');
      assert.deepEqual(fs.readFileSync(path.join(outR,'sub','source'+ext)),payload);
    }
  }
});

test('Rust font actions preserve window script bytes around the override and report the same theme tokens', t => {
  const root=temp(t),data=path.join(root,'data'),js=path.join(root,'js'),fontDir=path.join(root,'fonts');
  for (const dir of [data,js,fontDir]) fs.mkdirSync(dir);
  const font=path.join(root,'tiny.otf'),target=path.join(fontDir,'mplus-1m-regular.ttf');
  fs.writeFileSync(font,Buffer.from('OTTOsynthetic font'));
  assert.equal(value(native.rpgInstallFont(data,font)),fonts.installRpgFont(data,font));
  assert.deepEqual(fs.readFileSync(target),fs.readFileSync(font));
  assert.equal(JSON.parse(native.rpgInstallFont(data,target)).error.message,'The selected font is already installed');
  const script=path.join(js,'rpg_windows.js');
  for (const source of ['', '// UI\r\nx();', 'preface\nWindow_Base.prototype.standardFontSize= function() { return 28; }\nafter']) {
    fs.writeFileSync(script,source);
    fonts.changeRpgFontSize(data,33);
    const expected=fs.readFileSync(script);
    fs.writeFileSync(script,source);
    assert.equal(value(native.rpgChangeFontSize(data,33)),script);
    assert.deepEqual(fs.readFileSync(script),expected);
  }
  assert.deepEqual(value(native.rpgThemes()),themes);
});
