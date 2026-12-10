# Pre-flight перед мейннет-пилотом Fusion

Для оператора пилота. Источник цифр: план развёртывания оператора (сценарий 2, `key_1`, новая канистра, Pauser = отдельная ops-identity). Термины — по [глоссарию](../glossary.md).

**Что это и чем не является.** Только чтение: ничего не подписывается, ни одна транзакция Minter не отправляется, канистра не меняется. Зелёный pre-flight **не заменяет** отдельное решение оператора на пополнение конкретного адреса конкретной суммой и не заменяет аудит. Автор документа мейннет не трогает: проверку на тестнете подготовил он, запускает оператор.

## 1. Как запустить

```bash
# 0. один раз: собрать проверку (нужен тулчейн из rust-toolchain.toml)
cargo build --release -p fusion-preflight-cli          # target/release/fusion-preflight

# 1. файл плана: копия шаблона, все <FILL: …> заменить
cp docs/ops/mainnet-pilot.expected.template.json plan.json

# 2. собрать факты (только чтение; нужна identity Owner или Pauser)
CANISTER=<canister id> NODE_URL=https://<узел Minter мейннета> DFX_IDENTITY=<owner|pauser> \
  tools/preflight-collect.sh out/
# NODE_URL — тот же узел, что RPC_BASE сборки: сборщик сверяет его с `build.rpc_base` канистры и при расхождении падает (код 3); строка 4 сверяет rpc_base в wasm с планом

# 3. сверить
target/release/fusion-preflight --expected plan.json --observed out/observed.txt --external out/external.json
```

Код выхода: `0` — все 29 проверок зелёные (GO для этого этапа), `1` — есть FAIL (NO-GO), `2` — плохой вход (опечатка в плане, не Candid, `Err` от канистры). Плохой вход никогда не бывает «зелёным». `--json` выводит то же в JSON, его можно приложить к issue-журналу пилота (без секретов; адреса узлов в issue не вставлять).

`tools/preflight-collect.sh` выполняет ровно: `dfx canister --network ic call <id> get_preflight_observed --query`, `dfx canister --network ic info <id>`, `dfx canister --network ic call <id> get_minter_address` (публичный, ничего не подписывает) и три `curl` GET (`/status`, `/address/<Mx…>`, `/estimate_tx_commission/<черновик>`). Тест скрипта: `tools/test-preflight-collect.sh` (подменяет `dfx` и `curl`, проверяет, что других команд нет).

## 2. Чек-лист

Каждая строка = одна проверка `fusion-preflight` (id в колонке «Проверка»). Порядок — как в отчёте.

| # | Что | Ожидание (план) | Проверка | Что делает оператор руками |
|---|---|---|---|---|
| 1 | Профиль плана | `mainnet`: непустое имя сети, не `minter-deneb-testnet-1` (сравнение точное), ключ `key_1`, сборка `icp-mainnet` | `profile` | Заполнить `plan.json` |
| 2 | Сеть в сборке | `EXPECTED_NETWORK` в wasm = живое имя сети мейннета | `network.build` | Перед сборкой: `curl <узел>/status`, имя сети и `catching_up: false` (в статусах было `minter-mainnet-5`, в unit-тесте `minter-mainnet-6`; **на память не опираться**), подставить в `EXPECTED_NETWORK` |
| 3 | Сеть сейчас | `/status.network` узла = сеть плана, узел не `catching_up`, не testnet | `network.live` | — (собирает `preflight-collect.sh`) |
| 4 | Узел в сборке | `rpc_base` в wasm = узел мейннета из плана (параметр сборки `RPC_BASE`, обязателен вместе с `EXPECTED_NETWORK`, только `https://`) | `network.rpc_base` | Собрать с `RPC_BASE` узла мейннета и `EXPECTED_NETWORK` из его `/status` |
| 5 | Флаг сборки | `--features icp-mainnet` | `build.icp_mainnet` | — |
| 6 | Имя ключа | `key_1` (не `test_key_1`: его могут заменить, адрес сменится) | `key.name` | `init` с `key_name = "key_1"` |
| 7 | Привязка ключа | путь `deneb-fusion/<сеть>/payment-agent/v1`, `legacy = false` | `key.binding` | **До и после любого обновления** снять `get_key_binding` и сравнить (п. 3.2) |
| 8 | Хеш wasm | `module hash` канистры = sha256 из `tools/build-wasm-linux.sh` на итоговом коммите main | `wasm.hash` | Эталон пилота — хеш Linux-сборки (Docker, `linux/amd64`, образ `rust` по digest), а не `tools/build-wasm.sh` на Mac. Запуск: `EXPECTED_NETWORK=… RPC_BASE=… tools/build-wasm-linux.sh --features icp-mainnet` (features: только `icp-mainnet` или без флага). Скрипт собирает HEAD дважды из разных каталогов (и на хосте, и в контейнере), сверяет хеши и sha256 файла, печатает хеш и коммит. Хеш должен совпасть с независимой сборкой security; не совпал — не ставить ни один из двух wasm, пока причина не найдена. Ставить сырой `.wasm` из `out/`, не `.gz` |
| 9 | Controllers | не меньше двух, без blackhole, ровно как в плане | `icp.controllers` | Решение оператора |
| 10 | Owner | принципал из плана | `roles.owner` | — |
| 11 | Pauser | отдельная ops-identity из плана, не Owner | `roles.pauser` | Пауза-учения (п. 3.1) |
| 12 | Пауза | `Paused` до решения оператора и после учений | `pause.state` | — |
| 13 | Limit | единственный Limit BIP: `per_tx` 10, `daily` 700 | `policy.limits` | — |
| 14 | Резерв газа | `gas_reserve_per_tx` 200 (> 0) | `policy.gas_reserve` | Замер комиссии — пункт `policy.send_fee`; если она выше 200 BIP, уменьшить `max_payload_bytes` или поднять резерв и `daily` и обновить план |
| 15 | Лимит payload | `max_payload_bytes` 32 (≤ 1024), ровно как в плане | `policy.payload_cap` | — |
| 16 | Комиссия Send | живая комиссия BIP Send с payload длиной `max_payload_bytes` > 0 и ≤ `gas_reserve_per_tx`, замер сделан именно на этой длине | `policy.send_fee` | — (собирает `preflight-collect.sh`: берёт лимит из канистры, строит черновик без подписи этой длины (пустое поле подписи, как у кошелька) и спрашивает `/estimate_tx_commission`) |
| 17 | `daily` хватает | `daily` ≥ `per_tx` + `gas_reserve_per_tx` | `policy.daily_covers_payout` | — |
| 18 | Свопы выключены | `swap_floors` пуст | `policy.swaps_off` | — |
| 19 | Split пуст | сценарий 2: нет `shares` | `policy.split_off` | — |
| 20 | Расписание выключено | `mainnet`: нет получателей, `max_periods` 0, раннер и таймер выключены (сценарий 2); `testnet`: не проверяется | `schedule.off` | Не вызывать `set_schedule`/`enable_runs` на канистре пилота |
| 21 | Белый список | `payout_allowlist` = ровно адреса поставщиков из плана | `policy.allowlist` | Адреса — только команды, согласованные заранее |
| 22 | VendorPolicy | поставщики daily 15 / monthly 40; `total_daily` 25; `total_monthly` 80; `approval_threshold` 5 (0 < порог ≤ `per_tx`) | `vendors.policy` | — |
| 23 | Поставщики в списке | каждый поставщик есть в `payout_allowlist` | `vendors.allowlisted` | — |
| 24 | Cycles | баланс ≥ `min_cycles_balance` (1,5 TC), CyclesBudget 200 B/сутки | `cycles` | Запас на 30 дней простоя (≈ 0,03 TC) входит в минимум |
| 25 | Journal чистый | нет intent в пути, нет `Unknown`/`Rejected`/`Superseded` | `journal.clean` | Пока есть intent в пути, код не обновлять |
| 26 | Сверка nonce | `transaction_count` адреса на Minter = наибольший nonce, занятый в Journal | `journal.nonce` | Если не равно: `reconcile_intent`, разбор, потом снова |
| 27 | Новая канистра | 0 подписей, 0 intent, 0 транзакций адреса | `canister.fresh` | В профиле `mainnet` `fresh = false` — провал: повторные проверки во время пилота этот пункт не проходят, это ожидаемо |
| 28 | Адрес | `get_minter_address` = адрес, опубликованный и согласованный | `address.published` | Опубликовать адрес до решения оператора |
| 29 | Пополнение | сумма плана ≥ `per_tx` + резерв, ≤ потолка плана (1000 BIP); `before_funding`: баланс 0; `after_funding`: баланс в [выплата + резерв, потолок] | `funding` | Пополнение — только после отдельного решения оператора на адрес и сумму |

**Лимит payload пилота — 32 байта.** Комиссия Send растёт примерно на 1,88 BIP за байт payload (`payload_byte` 0,0002 USDTE). Замер на узле мейннета 10.12: пустой payload ≈ 94 BIP, 1024 байта ≈ 2018 BIP. При 32 байтах — 154,1 BIP (тот же замер, черновик `preflight-collect.sh --send-fee-draft 32`), это меньше резерва 200 BIP. Длинный payload резерв не покрывает, поэтому лимит задаёт owner в `set_rules`, а не берётся максимум 1024.

**Условие пилота: комиссия перед каждой выплатой.** Комиссия считается в USDTE, а в BIP растёт, когда курс BIP падает: замер 154,1 BIP против резерва 200 BIP оставляет запас около 23 %, и он не постоянный. Поэтому оператор перед КАЖДОЙ выплатой заново меряет комиссию Send на длине `max_payload_bytes`:

```bash
CAP=32   # max_payload_bytes из get_preflight_observed
curl -fsS "$NODE_URL/estimate_tx_commission/0x$(tools/preflight-collect.sh --send-fee-draft $CAP)" | jq -r .commission
```

`--send-fee-draft <cap>` только печатает черновик транзакции (без сети), комиссию спрашивает `curl`; `NODE_URL` тот же, что `RPC_BASE` сборки. Если комиссия (в pip) выше `gas_reserve_per_tx`, выплату не делать: сначала Owner поднимает резерв через `set_rules` (вместе с `daily`, пункт 17), затем прогон `fusion-preflight` на новом плане.

## 3. Что проверить руками (не автоматизируется)

### 3.1 Учения: пауза и снятие паузы

Выполняет оператор на **новой пустой канистре до пополнения**. Ожидания проверены локально (реплика `dfx`, не мейннет):

| Шаг | Вызов | Ожидание |
|---|---|---|
| 1 | Pauser: `resume` | `Err(Access(Unauthorized { action = Resume; role = Pauser }))` |
| 2 | Owner: `resume` | `Ok(Running)` |
| 3 | Pauser: `pause` | `Ok(Paused)` |
| 4 | `get_preflight_observed`, затем `fusion-preflight` | `pause.state` зелёный (`Paused`) |
| 5 | Pauser: `resume` | снова `Err(Unauthorized)`: Pauser не снимает паузу |
| 6 | Owner: `resume` только на время прогона после решения оператора и после зелёного отчёта | `Ok(Running)` |

Закончить учения на `Paused`.

### 3.2 `get_key_binding` до и после обновления

```bash
dfx canister --network ic call <id> get_key_binding --query   # до обновления: сохранить вывод
# …обновление, только при пустом in flight…
dfx canister --network ic call <id> get_key_binding --query   # после: вывод должен совпасть
```

Должно совпасть всё: `key_name`, `derivation_path`, `legacy`. После обновления также `get_minter_address`: адрес тот же. Любое расхождение — стоп, не пополнять.

### 3.3 Транзакция `Failed` или `Unknown`

Подписанная транзакция Minter не истекает, а nonce при ошибке не двигается: те же байты могут пройти позже. Таймер на mainnet выключен, `Failed` сам не пересверяется. Порядок:

1. Pauser или Owner: `pause`. Новых выплат не подписывать, пока intent не закрыт.
2. Руками сверить `transaction_count` адреса агента на узле с nonce intent.
3. Дальше путь зависит от статуса:
   - **`Submitted` или `Unknown`**: `reconcile_intent` (работает на паузе) до `Confirmed` или `Dropped`.
   - **`Failed`**: `reconcile_intent` не выход, он только перечитает старый провал. Выход один: повторить те же байты (`submit_intent`), как ниже, потом сверка. Новый nonce поверх открытого intent не создавать.

**Повтор `Failed` теми же байтами.** `submit_intent` на паузе заблокирован, поэтому Owner снимает паузу только на этот вызов.

Перед `resume` проверить (`get_preflight_observed --query`, `get_journal`):

- расписание и таймер выключены: `schedule.runner_enabled = false`, `timer_on = false` (иначе таймер пойдёт подписывать, пока пауза снята);
- в Journal нет другого открытого intent, кроме этого `Failed` (нет `Prepared`, `Submitted`, `Unknown`).

Затем одна команда: пауза возвращается при любом исходе, в том числе когда `submit_intent` упал или завис, а ответ `resume` потерялся (`;` перед `pause`, не `&&`).

```bash
ID=<canister id>; N=<номер intent>; OWNER=<owner identity>
dfx canister --network ic --identity "$OWNER" call "$ID" resume && \
  dfx canister --network ic --identity "$OWNER" call "$ID" submit_intent "($N : nat64)"; \
  dfx canister --network ic --identity "$OWNER" call "$ID" pause
```

Если команду оборвали посередине, сразу выполнить `pause` вручную. Всегда после неё прочитать состояние паузы: `get_preflight_observed --query` (или `fusion-preflight`, проверка `pause.state`) должно показать `Paused`. Только после этого `reconcile_intent <N>` до `Confirmed` или `Dropped` и повторная сверка `transaction_count` с nonce.

### 3.4 Прочее

- Входящее сканирование канистры (`agent.rs`, `incoming_window`) требует, чтобы узел отдавал `/transactions?query=`; иначе оно не работает. Пилот — только сценарий 2 (оплата счёта), сканирование в пилот не входит.
- Рабочий порядок остаётся: сверка сети → сборка → канистра на паузе → адрес опубликован → этот pre-flight → решение оператора → пополнение → негативные тесты → счета.
- Журнал пилота ведите отдельно: вставляйте в него `--json` отчёт без адресов узлов и без секретов.

## 4. Чего проверка не делает

- Меряет комиссию только Send на длине `max_payload_bytes`; Multisend и свопы этим пунктом не покрыты.
- Не доказывает, что у канистры нет другого controller, кроме названных: сверяет список из `dfx canister info` с планом.
- Не заменяет аудит безопасности и решение оператора.
- `preflight-collect.sh` проверен на подменённых `dfx`/`curl` и текстовый вывод `dfx` 0.33.1 разобран на локальной реплике; против живой канистры на ICP mainnet и узла Minter мейннета не запускался (автор документа мейннет не трогает). Первый запуск на тестнетной канистре с профилем `testnet` безопасен и показывает, как выглядит отчёт.
- Формат `/status` и `/address/<Mx…>` узла мейннета скрипт читает так же, как канистра (`network`, `catching_up`, `transaction_count`, `balance[].value`, `commission`); при другом формате скрипт падает (fail closed), а не пропускает.
