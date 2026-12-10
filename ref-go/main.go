// Second, independent reference: official minter-go-sdk v2.6.1.
// 1) rebuilds every JS-SDK vector tx (Send / SellSwapPool) and compares signed bytes;
// 2) decodes the canister-signed txs from the local replica and recovers the sender.
package main

import (
	"encoding/json"
	"fmt"
	"math/big"
	"os"
	"regexp"
	"strings"

	"github.com/MinterTeam/minter-go-sdk/v2/transaction"
)

type vec struct {
	Signer struct{ PrivateKey string `json:"private_key"`; Address string } `json:"signer"`
	Txs []struct {
		Name     string
		Nonce    uint64
		ChainID  int `json:"chain_id"`
		GasPrice uint8 `json:"gas_price"`
		GasCoin  uint64 `json:"gas_coin"`
		Type     int
		Data     map[string]any
		Payload  string `json:"payload_utf8"`
		SignedTx string `json:"signed_tx"`
	} `json:"txs"`
}

func pip(s any) *big.Int { v, _ := new(big.Int).SetString(s.(string), 10); return v }

func main() {
	raw, _ := os.ReadFile("../vectors/minter_js_sdk_vectors.json")
	var v vec
	if err := json.Unmarshal(raw, &v); err != nil { panic(err) }
	fail := false
	for _, t := range v.Txs {
		var data transaction.Data
		switch t.Type {
		case 1:
			d, err := transaction.NewSendData().SetCoin(uint64(t.Data["coin"].(float64))).SetValue(pip(t.Data["value_pip"])).SetTo(t.Data["to"].(string))
			if err != nil { panic(err) }
			data = d
		case 0x17:
			d := transaction.NewSellSwapPoolData().SetValueToSell(pip(t.Data["valueToSell_pip"])).SetMinimumValueToBuy(pip(t.Data["minimumValueToBuy_pip"]))
			for _, c := range t.Data["coins"].([]any) { d.AddCoin(uint64(c.(float64))) }
			data = d
		default:
			fmt.Printf("%-34s skipped (type %d not rebuilt in Go)\n", t.Name, t.Type)
			continue
		}
		tx, err := transaction.NewBuilder(transaction.ChainID(t.ChainID)).NewTransaction(data)
		if err != nil { panic(err) }
		tx.SetNonce(t.Nonce).SetGasPrice(t.GasPrice).SetGasCoin(t.GasCoin)
		if t.Payload != "" { tx.SetPayload([]byte(t.Payload)) }
		signed, err := tx.Sign(v.Signer.PrivateKey)
		if err != nil { panic(err) }
		enc, _ := signed.Encode()
		ok := strings.TrimPrefix(enc, "0x") == t.SignedTx
		fail = fail || !ok
		fmt.Printf("%-34s go_sdk_bytes == js_sdk_bytes == rust_bytes: %v\n", t.Name, ok)
	}
	log, _ := os.ReadFile("../evidence/local_replica_calls.txt")
	addr := regexp.MustCompile(`Ok = "(Mx[0-9a-f]{40})"`).FindStringSubmatch(string(log))[1]
	for _, m := range regexp.MustCompile(`signed_tx_hex = "(0x[0-9a-f]+)"`).FindAllStringSubmatch(string(log), -1) {
		d, err := transaction.Decode(m[1])
		if err != nil { panic(err) }
		sender, err := d.SenderAddress()
		ok := err == nil && sender == addr
		fail = fail || !ok
		fmt.Printf("canister tx type=%v chain=%v sender=%s == canister %s: %v\n", d.Data().Type(), d.GetTransaction().ChainID, sender, addr, ok)
	}
	if fail { fmt.Println("RESULT: FAIL"); os.Exit(1) }
	fmt.Println("RESULT: PASS")
}
