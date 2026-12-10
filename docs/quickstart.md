# Быстрый старт

Что получите: собранные и проверенные крейты ядра, `.did`, совпадающий с кодом, и локальную канистру `fusion_agent` с ролями и правилами. Шаги 1–3 не требуют сети Minter и средств.

> ⚠ **Только тестнет.** Адрес канистры одинаков в тестнете и в мейннете Minter (см. [security.md](security.md) §5). **Никогда не отправляйте на него средства мейннета.**
> ⚠ **Локальная реплика тоже ходит в тестнет.** Канистра на локальной реплике выполняет HTTPS outcalls к узлу тестнета Deneb, а значит, подписанное ею может реально уйти в сеть. Не включайте таймер (`schedule_enable`) и не подписывайте на локальной реплике, если у адреса канистры есть средства, которые вы не готовы потратить.
> ⚠ Не кладите сид-фразы, PEM-файлы identity и ключи в git, тикеты и чаты.

## 0. Требования

| Что | Версия |
|---|---|
| Rust | stable + target `wasm32-unknown-unknown` (`rust-toolchain.toml`) |
| dfx | проверено на 0.33.1. Миграция на `icp-cli` **[планируется]** |
| Python 3 | для `tools/json2candid.py` и `fusion.sh` |
| Node.js, Go | необязательно: сверка с `minter-js-sdk` (`ref-js/`) и `minter-go-sdk` (`ref-go/`) |

## 1. Тесты (без сети)

`EXPECTED_NETWORK` и `RPC_BASE` обязательны (без значений по умолчанию). Сборка без них не проходит. `EXPECTED_NETWORK` — имя сети из `/status.network` узла, `RPC_BASE` — адрес узла Minter с HTTPS. Для основной сети Minter `EXPECTED_NETWORK=minter-mainnet-5`, а `RPC_BASE` — адрес любого узла Minter с HTTPS.

```bash
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> cargo test --workspace --features fusion-signing/local-signer
```

Feature `local-signer` включает тестовый ключ в памяти; в канистру она не попадает. В тесты входят векторы из официального `minter-js-sdk` (`vectors/minter_js_sdk_vectors.json`): байты, sign hash, подпись и транзакция совпадают побайтно. Сюда же входят тест `candid_interface_is_up_to_date` (`.did` совпадает с Rust-типами) и `compile_fail`-доктесты: без `Authorization` подписать нельзя.

Если вы поменяли типы интерфейса, перегенерируйте `.did`:

```bash
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> UPDATE_DID=1 cargo test -p fusion_agent candid_interface
```

## 2. Сборка wasm

```bash
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> cargo build -p fusion_agent --target wasm32-unknown-unknown --release --locked
EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> cargo build -p fusion_agent --target wasm32-unknown-unknown --release --locked --features icp-mainnet  # ICP mainnet (pricing v2)
# reproducible release build (how to get the hash: README): EXPECTED_NETWORK=<network> RPC_BASE=https://<minter-node> tools/build-wasm.sh --features icp-mainnet
```

## 3. Локальная канистра

```bash
dfx start --background
dfx deploy fusion_agent --argument '(record { key_name = "dfx_test_key"; pauser = null })'   # key_name обязателен
dfx canister call fusion_agent get_roles
dfx canister call fusion_agent get_minter_address
```

Owner — principal, который установил канистру. Pauser можно задать сразу (`pauser = opt principal "…"`) или позже:

```bash
./fusion.sh set-pauser <principal>     # только owner; pauser ≠ owner, не анонимный
./fusion.sh set-pauser none            # снять
```

`key_1` на локальной реплике — локальный детерминированный ключ, то есть публичный тестовый ключ. Его адрес может совпасть с адресом у других разработчиков.

## 4. Правила, пауза, бюджет

Свежая канистра стоит на паузе и запрещает всё. Задайте правила (пример — `examples/rules.json`; адреса партнёров, полы свопа и резерв газа замените своими):

```bash
./fusion.sh set-rules examples/rules.json   # JSON → Candid (tools/json2candid.py), dfx сверяет с .did
./fusion.sh rules
./fusion.sh cycles-budget 150000000000      # 150 B cycles в сутки; без бюджета подписи и outcalls запрещены
./fusion.sh resume                          # только owner; set_rules паузу не снимает
./fusion.sh pause                           # owner или pauser
./fusion.sh state
```

`fusion.sh` — минимальный CLI владельца поверх `dfx canister call`. Ключей он не держит, все проверки делает канистра. Сеть выбирается `NET=local|ic`, identity — `IDENT=<имя>`.

## 5. Тестнет Deneb

Нужны тестовые BIP на адресе канистры. Перед каждой подписью и отправкой канистра сама проверяет, что `/status.network` равен `EXPECTED_NETWORK`, с которым собрана канистра (для прогонов v0.1 это `minter-deneb-testnet-1`).

```bash
./fusion.sh status                          # network_status
./fusion.sh balance                         # address_balance: nonce и балансы
./fusion.sh send Mx… 0 1000000000000000 "hello"   # prepare_send; адрес должен быть в allowlist
./fusion.sh submit <intent_id>              # отправить сохранённые байты
./fusion.sh reconcile <intent_id>           # сверка; повторять до конечного статуса: Confirmed или Dropped (Failed — открыт, см. submit_intent)
```

Полный цикл платёжного агента:

```bash
./fusion.sh skip <height>          # начать скан после этой высоты
# переведите монету приёма на адрес канистры
./fusion.sh scan <to_height>       # найти платёж; или ./fusion.sh claim Mt…
./fusion.sh process <payment_id>   # своп: minAmountOut = max(пол проскальзывания, пол пары)
./fusion.sh submit <id>; ./fusion.sh reconcile <id>
./fusion.sh due                    # кому пора платить
./fusion.sh payout Mx…
```

Подпись и отправка — разные шаги, так задумано. `prepare_*` подписывает и кладёт байты в журнал, `submit_intent` их отправляет. Повторный `submit` шлёт те же байты и вторую транзакцию не создаёт.

## 6. Сценарии 2 и 3

```bash
./fusion.sh set-vendors examples/vendors.json
./fusion.sh invoice inv-1 Mx… 3000000000000000000   # register_invoice(id, vendor, amount : nat)
./fusion.sh approve inv-1                            # если выше порога
./fusion.sh pay inv-1                                # подпись + отправка
./fusion.sh set-schedule examples/schedule.json
./fusion.sh runner-on 20                             # таймер, тик каждые 20 с — см. предупреждение выше
./fusion.sh schedule
./fusion.sh runner-off
```

## 7. Типичные ошибки

Ошибки приходят как `variant FusionError`, а не строкой:

| Ошибка | Причина |
|---|---|
| `Policy = variant { Paused }` | канистра на паузе (так после установки и после обновления со старым состоянием) |
| `Policy = variant { CoinNotAllowed = … }` | у монеты нет `limits` (или у BIP, раз газ в BIP) |
| `Policy = variant { NoGasReserve }` | `gas_reserve_per_tx = 0` |
| `Policy = variant { PayloadTooLong = … }` | payload длиннее `max_payload_bytes` (после обновления со старым состоянием лимит 0: задайте его в `set_rules`) |
| `Policy = variant { NoSwapFloor = … }` / `QuoteBelowFloor` | у пары нет `swap_floors` / котировка узла ниже пола |
| `CyclesBudget = …` | суточный бюджет cycles 0 или исчерпан |
| `Journal = variant { InFlight = … }` | есть Intent в пути: вызовите `reconcile_intent`, новый не создавайте |
| `WrongNetwork = …`, `NodeCatchingUp`, `Rpc` | узел не равен `EXPECTED_NETWORK`, отстаёт (`catching_up`) или `/status` недоступен |
| `Busy = …` | идёт параллельная подпись, повторите позже |
| `Access = variant { Unauthorized = … }` | у вызывающего нет роли для этого действия |
| `InvalidArgument = "… page full …"` | в окне скана 20 и больше транзакций |
