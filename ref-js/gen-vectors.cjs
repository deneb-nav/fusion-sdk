// Reference test vectors from the official Minter JS SDK (minter-js-sdk 0.46.2 / minterjs-tx 12.0.3).
// Uses ONLY fixed throwaway test keys derived from public strings. Never real keys.
const crypto = require('crypto');
const sdk = require('minter-js-sdk');
const {privateToAddress, privateToPublic} = require('ethereumjs-util');
const {convertToPip} = require('minterjs-util');

const testKey = (label) => crypto.createHash('sha256').update('deneb-fusion-poc-test-key:' + label).digest();

const addresses = [];
for (let i = 0; i < 8; i++) {
  const pk = testKey('addr-' + i);
  addresses.push({
    private_key: pk.toString('hex'),
    public_key_uncompressed: '04' + privateToPublic(pk).toString('hex'),
    address: 'Mx' + privateToAddress(pk).toString('hex'),
  });
}

const signer = testKey('signer');
const signerAddr = 'Mx' + privateToAddress(signer).toString('hex');
const to = addresses[1].address;

const cases = [
  {name: 'send_bip_testnet_basic', params: {nonce: 1, chainId: 2, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.SEND, data: {to, value: '1.5', coin: 0}}},
  {name: 'send_zero_value_payload', params: {nonce: 7, chainId: 2, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.SEND, data: {to, value: '0', coin: 0}, payload: 'deneb-fusion poc'}},
  {name: 'send_custom_coin_gascoin', params: {nonce: 300, chainId: 2, gasPrice: 5, gasCoin: 1993, type: sdk.TX_TYPE.SEND, data: {to, value: '123456.000000000000000001', coin: 1993}}},
  {name: 'send_large_nonce_utf8_payload', params: {nonce: 16777216, chainId: 2, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.SEND, data: {to, value: '0.000000000000000001', coin: 0}, payload: 'оплата заказа #42'}},
  {name: 'send_mainnet_chainid_codec_only', params: {nonce: 1, chainId: 1, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.SEND, data: {to, value: '1', coin: 0}}},
  {name: 'sell_bonding_min_buy', params: {nonce: 2, chainId: 2, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.SELL, data: {coinToSell: 0, valueToSell: '10', coinToBuy: 1993, minimumValueToBuy: '9.5'}}},
  {name: 'sell_swap_pool_min_buy', params: {nonce: 3, chainId: 2, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.SELL_SWAP_POOL, data: {coins: [0, 1993], valueToSell: '100', minimumValueToBuy: '42.123'}}},
  {name: 'sell_swap_pool_multihop_zero_min', params: {nonce: 4, chainId: 2, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.SELL_SWAP_POOL, data: {coins: [1993, 0, 2065], valueToSell: '5', minimumValueToBuy: '0'}}},
  {name: 'multisend_three_mixed_coins', params: {nonce: 9, chainId: 1, gasPrice: 1, gasCoin: 0, type: sdk.TX_TYPE.MULTISEND, data: {list: [
    {to, coin: 0, value: '1'},
    {to: addresses[2].address, coin: 0, value: '2.5'},
    {to: addresses[3].address, coin: 1993, value: '0.01'},
  ]}, payload: 'deneb-fusion multisend'}},
];

const pip = (v) => BigInt('0x' + (convertToPip(v, 'hex') || '0')).toString();

const txs = cases.map(({name, params}) => {
  const unsigned = sdk.prepareTx({...params, signatureType: 1});
  const signHash = unsigned.hash(false).toString('hex');
  const signed = sdk.prepareSignedTx(params, {privateKey: signer});
  const d = params.data;
  const data = {};
  for (const [k, v] of Object.entries(d)) {
    if (k === 'list') data.list = v.map((it) => ({to: it.to, coin: it.coin, value_pip: pip(it.value)}));
    else if (['value', 'valueToSell', 'minimumValueToBuy'].includes(k)) data[k + '_pip'] = pip(v);
    else data[k] = v;
  }
  const decoded = sdk.decodeTx(signed.serializeToString());
  return {
    name,
    nonce: params.nonce, chain_id: params.chainId, gas_price: params.gasPrice, gas_coin: params.gasCoin,
    type: Number(params.type), data, payload_utf8: params.payload || '',
    data_rlp: unsigned.data.toString('hex'),
    sign_hash: signHash,
    signed_tx: signed.serialize().toString('hex'),
    signature_data: signed.signatureData.toString('hex'),
    sender_recovered_by_sdk: signed.getSenderAddressString(),
    decoded_ok: decoded.type === params.type,
  };
});

const out = {
  generator: 'minter-js-sdk@0.46.2 + minterjs-tx@12.0.3 (ref-js/gen-vectors.cjs)',
  note: 'Throwaway keys = sha256("deneb-fusion-poc-test-key:<label>"). Not real keys.',
  addresses,
  signer: {private_key: signer.toString('hex'), address: signerAddr},
  txs,
};
require('fs').writeFileSync(__dirname + '/../vectors/minter_js_sdk_vectors.json', JSON.stringify(out, null, 2));
console.log('signer', signerAddr);
for (const t of txs) console.log(t.name, t.sign_hash.slice(0, 16), t.sender_recovered_by_sdk === signerAddr, t.decoded_ok);
