// Independent check with the official Minter JS SDK: decode canister-signed txs,
// verify signature and recover sender; derive address from the canister pubkey.
const fs = require('fs');
const sdk = require('minter-js-sdk');
const {Tx} = require('minterjs-tx');
const {publicToAddress} = require('ethereumjs-util');
const secp = require('secp256k1');

const log = fs.readFileSync(__dirname + '/../evidence/local_replica_calls.txt', 'utf8');
const pubHex = log.match(/Ok = "([0-9a-f]{66})"/)[1];
const canisterAddr = log.match(/Ok = "(Mx[0-9a-f]{40})"/)[1];
const unc = Buffer.from(secp.publicKeyConvert(Buffer.from(pubHex, 'hex'), false));
const sdkAddr = 'Mx' + publicToAddress(unc.slice(1)).toString('hex');
console.log('canister pubkey (compressed):', pubHex);
console.log('address from canister:', canisterAddr, '| address by SDK from same pubkey:', sdkAddr, '| match:', sdkAddr === canisterAddr);

let ok = sdkAddr === canisterAddr;
for (const m of log.matchAll(/sign_hash_hex = "([0-9a-f]{64})";[\s\S]*?signed_tx_hex = "(0x[0-9a-f]+)"/g)) {
  const [_, signHash, raw] = m;
  const tx = new Tx(raw);
  const valid = tx.verifySignature();
  const sender = tx.getSenderAddressString();
  const hashOk = tx.hash(false).toString('hex') === signHash;
  const d = sdk.decodeTx(raw);
  console.log(JSON.stringify({type: d.type, chainId: d.chainId, nonce: d.nonce, data: d.data, payload: d.payload, sig_valid: valid, sender, sender_is_canister: sender === canisterAddr, sign_hash_matches_sdk: hashOk}));
  ok = ok && valid && sender === canisterAddr && hashOk && String(d.chainId) === '2';
}
console.log(ok ? 'RESULT: PASS' : 'RESULT: FAIL');
process.exit(ok ? 0 : 1);
