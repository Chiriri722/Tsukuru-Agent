const fs = require('node:fs');
const path = require('node:path');

const csv = {
  id: 'rpg-message-csv',
  crate: 'rpgmv-rs',
  source: 'src/js/rpgmv/translation',
  fn: 'parseRpgMessageCsv',
  otherExports: ['rpgEntryContext', 'planRpgTranslations'],
  capture: ['test/unit/translation-lint.test.js', '^external-message CSV source and readback'],
  adapter: `pub fn parse_rpg_message_csv(source: String, strict_columns: Option<bool>) -> Result<serde_json::Value, String> {
    rpgmv_rs::apply::parse_rpg_message_csv(&source, strict_columns.unwrap_or(false))
        .map(serde_json::Value::Object)
        .map_err(|error| format!("RPG_OPERATION_ERROR {}", error.to_json()))
}`,
  inputs() {
    const samples = [
      '\uFEFF移動,Go 😀\r\n戦闘,전투\r\n', 'entry,"A,B"\nnext,"a""b"',
      '__proto__,literal\nconstructor,constructor\n2,second\n1,first',
      '  "key" ,\t"translated" \r\n', 'a,"line 1\r\nline 2"\n',
      '"",\n\n', 'a,first\na,second\n', '#1,\\V[1] \\M[戦闘]', 'one',
      'a,b,c', 'a,"not closed', 'a,"closed"tail\r\n', '$map,ordinary key', '$num,1',
    ];
    return samples.flatMap(source => [[source, false], [source, true]]);
  },
};

const dataPath = {
  id: 'rpg-data-path',
  crate: 'rpgmv-rs',
  source: 'src/js/rpgmv/applyPlan',
  fn: 'readRpgDataPath',
  otherExports: ['loadRpgApplyPlan', 'isExtractionOnlyComment', 'setRpgDataPath'],
  capture: ['test/contract/rust-rpg-apply.test.js', '^RPG data paths'],
  adapter: `pub fn read_rpg_data_path(target: serde_json::Value, data_path: String) -> Result<String, String> {
    rpgmv_rs::apply::read_data_path(&target, &data_path)
        .map(str::to_owned)
        .map_err(|error| format!("RPG_OPERATION_ERROR {}", error.to_json()))
}`,
  inputs() {
    const event = { pages: [{ list: [
      { code: 101, parameters: ['Actor1', 0, 0, 2, '화자'] },
      { code: 401, parameters: ['일본어 日本語 😀'] },
      { code: 102, parameters: [['Yes', 'No'], 0, 0, 2, 0] },
    ] }] };
    const mapping = { events: [null, event], displayName: 'Map 01', note: '' };
    const paths = ['displayName', 'note', 'events.1.pages.0.list.0.parameters.0',
      'events.1.pages.0.list.0.parameters.4', 'events.1.pages.0.list.1.parameters.0',
      'events.1.pages.0.list.2.parameters.0.0', 'events.1.pages.0.list.2.parameters.0.1',
      'events.0.pages', 'events.2', 'events.length', 'events.1.pages.0.list.1.code'];
    return [...paths.map(key => [mapping, key]), [[null, { name: 'Actor' }], '1.name'],
      [{ terms: { commands: ['싸우다'] } }, 'terms.commands.0'],
      [{ '01': 'zero-padded', '0': 'zero', '\u65e5本': 'text' }, '01'],
      [{ '01': 'zero-padded' }, '0'], [{ nested: {} }, 'nested.missing'],
      [{ safe: 'ok' }, 'constructor.name'], [null, 'name'],
      [{ $object: { $map: 'message' } }, '$object.$map'],
      ...generateFreshInputs(dataPath, 256, 91677).map(sample => sample.args)];
  },
};

// rust-anything's JS bridge knows built-in errors. Carry the native OperationError fields across N-API.
function installOperationErrorBridge(dir, fn) {
  fs.appendFileSync(path.join(dir, 'index.cjs'), `
class OperationError extends Error {
  constructor({ code, message, details }) {
    super(message);
    this.name = 'OperationError';
    this.code = code;
    this.details = details;
  }
}
const bridgedOperation = module.exports.${fn};
module.exports.${fn} = (...args) => {
  try { return bridgedOperation(...args); }
  catch (error) {
    const prefix = 'RPG_OPERATION_ERROR ';
    if (!error.message?.startsWith(prefix)) throw error;
    throw new OperationError(JSON.parse(error.message.slice(prefix.length)));
  }
};\n`);
}

// Stock fuzz mostly generates nonexistent data paths. Also draw paths and CSV rows from game-shaped data.
function generateFreshInputs(unit, count, seed) {
  let state = seed >>> 0;
  function pick(limit) {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return Math.floor(state / 0x100000000 * limit);
  }
  const words = ['日本語', '한글 😀', 'quoted "text"', 'a,b', 'line\r\nbreak', '\\V[1]', ''];
  const samples = [];
  for (let i = 0; i < count; i++) {
    const value = words[pick(words.length)] + i;
    let args;
    if (unit === csv) {
      const key = 'msg_' + pick(100);
      const quoted = '"' + value.replaceAll('"', '""') + '"';
      const rows = [`${key},${quoted}`, `item_${i},${quoted}`];
      if (i % 4 === 0) rows.push(`${key},replacement`);
      if (i % 7 === 0) rows.push('unexpected,third,column');
      args = [(i % 2 ? '' : '\uFEFF') + rows.join(i % 3 ? '\r\n' : '\n'), i % 5 !== 0];
    } else if (i % 3 === 0) {
      const actor = { name: value, nickname: 'Nick ' + value, profile: 'Profile ' + value };
      const field = ['name', 'nickname', 'profile', 'missing'][pick(4)];
      args = [[null, actor], '1.' + field];
    } else if (i % 3 === 1) {
      const terms = { commands: ['Command ' + value], messages: { actionFailure: 'Failed ' + value } };
      const key = ['terms.commands.0', 'terms.messages.actionFailure', 'terms.commands.1'][pick(3)];
      args = [{ terms }, key];
    } else {
      const eventId = pick(9) + 1;
      const page = pick(4);
      const command = pick(5);
      const pages = Array.from({ length: page + 1 }, (_, p) => ({
        list: Array.from({ length: command + 1 }, (_, c) => {
          const line = value + ' ' + p + '.' + c;
          if (c % 3 === 0) return { code: 101, parameters: ['Actor1', 0, 0, 2, 'Speaker ' + line] };
          if (c % 3 === 1) return { code: 401, parameters: [line] };
          return { code: 102, parameters: [['Choice A ' + line, 'Choice B ' + line], 0, 0, 2, 0] };
        }),
      }));
      const events = Array(eventId + 1).fill(null);
      events[eventId] = { name: value, pages };
      const parameter = ['4', '0', '0.' + pick(2)][command % 3];
      const mapped = `events.${eventId}.pages.${page}.list.${command}.parameters.${parameter}`;
      args = [{ events }, i % 7 === 0 ? mapped + '.missing' : mapped];
    }
    samples.push({ fn: unit.fn, args });
  }
  return samples;
}

if (require.main === module) {
  const unit = [dataPath, csv].find(item => item.id === process.argv[2]);
  if (!unit) throw new Error('Unknown RPG gate input generator');
  const rows = generateFreshInputs(unit, Number(process.env.RUST_ANYTHING_CASES), Number(process.env.RUST_ANYTHING_SEED));
  for (const row of rows) process.stdout.write(JSON.stringify(row) + '\n');
}

module.exports = { rpgUnits: [csv, dataPath], installOperationErrorBridge };
