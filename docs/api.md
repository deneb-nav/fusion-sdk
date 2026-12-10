# API

Два уровня:
1. **Candid-интерфейс канистры `fusion_agent`.** Он реальный и типизированный. Источник правды — [`canisters/fusion_agent/fusion_agent.did`](../canisters/fusion_agent/fusion_agent.did). Файл генерируется из Rust-типов (`ic_cdk::export_candid!`), а тест `candid_interface_is_up_to_date` падает, если `.did` отстал от кода. Всё в таблицах ниже соответствует коду ветки `sdk-v0.1`.
2. **Клиенты SDK на Rust и TypeScript** **[планируется]**. Ниже дана предложенная форма, имена ещё не утверждены.

Метки статуса:
- **[реализовано]** — код и unit-тесты есть;
- **[проверено на тестнете]** — тот же путь прошёл на тестнете Deneb (PoC этапы 3–5 и прогон SDK v0.1). Внешнего аудита не было;
- **[планируется]**.

## 1. Соглашения

- **Типы.** JSON внутри `text` больше нет. Аргументы и ответы — Candid `record` и `variant`. Тест `candid_interface_has_no_json_text_results` проверяет, что ни один метод не возвращает голый `text`-результат вместо записи (кроме адреса, ключа и отправителя).
- **Результат.** Почти каждый метод возвращает `variant { Ok : T; Err : FusionError }`. В `.did` это типы `Result`, `Result_1`, …; номера генерируются, на них не опирайтесь, опирайтесь на `T`. Исключение — `get_roles`: он отдаёт `RolesView` без обёртки.
- **Суммы** — `nat` (в Rust `u128`, pip; 1 монета = 10^18 pip). В JS это `bigint`; `@dfinity/candid` сам отдаёт `nat` как `bigint`.
- **Монета** — `nat32` (`CoinId`, BIP = 0). **Адрес** — `text` `"Mx" + 40 hex`. Неверный адрес в аргументе даёт `Err(InvalidArgument)`.
- **Время.** День — `time / 86 400 с` (UTC). Период расписания — `time / period_secs`.
- **Доступ** — роли из `fusion-access`, см. §2. Каждый метод проверяет роль первой строкой, до любого чтения сети.
- **Сеть.** `EXPECTED_NETWORK` и `RPC_BASE` (узел Minter, только `https://`) — обязательные параметры сборки, без значения по умолчанию. Перед каждой подписью и отправкой канистра запрашивает `/status` и сверяет `network` с этим именем; если узел `catching_up` или `/status` недоступен — отказ (`Err(WrongNetwork)`, `Err(NodeCatchingUp)` или `Err(Rpc)`). Прогоны v0.1 собирались с `EXPECTED_NETWORK=minter-deneb-testnet-1`.

## 2. Роли

| Роль | Кто | Что может |
|---|---|---|
| `Owner` | principal, который установил канистру | всё |
| `Pauser` | необязательный principal; по умолчанию его нет. Назначает, меняет и снимает только owner (`InitArgs.pauser` или `set_pauser`) | только `pause` и чтение закрытых query. Не может `resume`, менять правила или двигать средства |
| `Anyone` | любой другой | `get_roles`, `get_key_binding`, `get_minter_address`, `get_public_key_hex`, `decode_sender` |

Pauser не может совпадать с owner и не может быть анонимным principal. Таблица прав — `fusion_access::allowed`, она покрыта тестами.

`Action` (в ошибке `Access.Unauthorized`): `Pause`, `Resume`, `Configure`, `Operate`, `SetPauser`, `ReadPrivate`, `ReadPublic`.

## 3. Методы

Типы аргументов и ответов — точные имена из `.did`.

### Установка, роли, пауза

| Метод | Тип | Доступ | Сигнатура | Статус |
|---|---|---|---|---|
| (init) | — | — | `(InitArgs)`, `InitArgs = record { key_name : text; pauser : opt principal }`. `key_name` обязателен, без значения по умолчанию, проверяется против сборки (см. security.md, раздел о ключе и адресе). Pauser по умолчанию нет (`null`) | [реализовано] |
| `get_roles` | query | любой | `() → RolesView { owner; pauser : opt principal }` | [реализовано] |
| `get_preflight_observed` | query | owner, pauser | `() → Result<PreflightObserved>`: сборка (сеть, `icp-mainnet`, `rpc_base`), ключ, роли, пауза, Rules, VendorPolicy, cycles, Journal (счётчики, наибольший занятый nonce), расписание (получатели, `max_periods`, раннер, таймер). Ничего не подписывает. Вход для `fusion-preflight` ([ops/mainnet-preflight.md](ops/mainnet-preflight.md)) | [реализовано] |
| `get_key_binding` | query | любой | `() → KeyBindingView { key_name; derivation_path : text; legacy : bool }`. Ничего не подписывает; после обновления путь должен остаться прежним | [реализовано] |
| `set_pauser` | update | owner | `(opt principal) → RolesView`. `null` снимает pauser | [реализовано] |
| `pause` | update | owner, pauser | `() → PauseState` | [реализовано] |
| `resume` | update | owner | `() → PauseState` | [реализовано] |

`PauseState = variant { Running; Paused }`. Свежая канистра и канистра после обновления со старым состоянием стоят в `Paused`. Пауза хранится отдельно от правил, поэтому `set_rules` её снять не может.

### Ключ и адрес (публичные)

| Метод | Тип | Сигнатура | Статус |
|---|---|---|---|
| `get_public_key_hex` | update | `() → text` сжатый SEC1-ключ, hex | [проверено на тестнете] |
| `get_minter_address` | update | `() → text` адрес `Mx…` | [проверено на тестнете] |
| `decode_sender` | query | `(text "0x…") → text` отправитель любой подписанной транзакции | [реализовано] |

Первые два — update-методы: первый вызов идёт к управляющей канистре ICP, дальше ответ берётся из кэша.

### Правила (сценарий 1)

| Метод | Тип | Доступ | Сигнатура | Статус |
|---|---|---|---|---|
| `get_rules` | query | owner, pauser | `() → Rules` | [реализовано] |
| `set_rules` | update | owner | `(Rules) → Rules`. Заменяет целиком. Проверяет сами правила, а также что текущие `VendorPolicy` и `Schedule` остаются допустимыми (`validate_config`) | [реализовано] |
| `get_agent_state` | query | owner, pauser | `() → AgentStateView { pause; day; signatures_issued; intents; spend; book }` | [реализовано] |

Схема `Rules` и смысл полей — в [policy-rules.md](policy-rules.md).

### Intake, своп, выплаты (сценарий 1)

| Метод | Тип | Доступ | Сигнатура | Статус |
|---|---|---|---|---|
| `intake_skip_to` | update | owner | `(nat64 height) → nat64` новый курсор | [проверено на тестнете] |
| `intake_scan` | update | owner | `(nat64 to_height) → ScanResult { from; to; outcomes : vec IntakeOutcome }`. Если в окне 20 и больше транзакций, вызов отклоняется: сузьте окно | [проверено на тестнете] |
| `intake_claim` | update | owner | `(text MtHash) → IntakeOutcome` | [проверено на тестнете] |
| `process_payment` | update | owner | `(nat64 payment_id) → Intent`. Своп через пул; `minAmountOut` = max(пол проскальзывания от котировки, закреплённый пол пары) | [реализовано] |
| `payouts_due` | query | owner, pauser | `() → vec Transfer { to; coin; value }` | [реализовано] |
| `prepare_payout` | update | owner | `(text Mx) → Intent` | [проверено на тестнете] |
| `prepare_send` | update | owner | `(to : text, coin : nat32, value : nat, payload : text) → Intent`. Ручная отправка через ту же политику | [реализовано] |
| `prepare_multisend` | update | owner | `(vec Transfer, payload : text) → Intent`. Пакет выплат (Minter Multisend, тип 0x0D). Каждого получателя проверяет политика; газ резервируется один раз на всю пачку | [реализовано] |
| `prepare_swap` | update | owner | `(coin_in : nat32, coin_out : nat32, value_in : nat, min_out : nat, payload : text) → Intent`. Ручной своп, прямой маршрут из 2 монет | [реализовано] |

`IntakeOutcome = variant { New : nat64; AlreadyKnown : nat64; Ignored : text }`.

`prepare_*` и `process_payment` **подписывают, но не отправляют**: после них вызывают `submit_intent`. В PoC те же пути назывались `prepare_send_testnet` и `prepare_pool_sell_testnet` и были проверены на тестнете. Типизированные версии там ещё не запускались.

### Журнал и отправка

| Метод | Тип | Доступ | Сигнатура | Статус |
|---|---|---|---|---|
| `network_status` | update | owner | `() → NetworkInfo { network; version; catching_up }` | [реализовано] |
| `address_balance` | update | owner | `() → AddressInfoView { address; info { transaction_count; balances : vec record { nat32; text } } }` | [реализовано] |
| `submit_intent` | update | owner | `(nat64) → Intent`. Отправляет сохранённые байты (повтор безопасен). Заблокирован на паузе | [проверено на тестнете] |
| `reconcile_intent` | update | owner | `(nat64) → Intent`. Сверка по хешу. Разрешена и на паузе | [проверено на тестнете] |
| `abandon_intent` | update | owner | `(nat64) → Intent`. Только если nonce не использован; статус `Superseded` (не конечный, книги не двигаются) | [реализовано] |
| `get_journal` | query | owner, pauser | `() → vec Intent`. Pauser получает `signed_tx_hex` пустым | [реализовано] |

В `balances` сумма передаётся как `text`: это строка ответа узла в том виде, как он её прислал. Перевод в `nat` — **[планируется]**.

`Intent = record { id; kind; nonce; tx_hash; signed_tx_hex; status : IntentStatus; submit_attempts; history }`.
`IntentStatus = variant { Prepared; Submitted; Confirmed : record { height }; Failed : record { code; message; height }; Unknown : record { reason }; Rejected : record { code; message }; Superseded : record { reason }; Dropped : record { reason } }`. Конечные: `Confirmed`, `Dropped`; `Failed` открыт (nonce не занят, те же байты можно отправить снова). `reconcile_intent` сверяет и другие открытые Intent с тем же nonce.

### Cycles

| Метод | Тип | Доступ | Сигнатура |
|---|---|---|---|
| `set_cycles_budget` | update | owner | `(nat daily_limit) → CyclesReport`. 0 — ничего нельзя |
| `get_cycles_report` | query | owner, pauser | `() → CyclesReport { balance; daily_limit; day; spent_today; summary : vec CostSummary; samples : vec CostSample }` |

### Сценарий 2: оплата услуг в рамках бюджета

Путь проверен на тестнете в PoC (этап 5); типизированная версия — [реализовано].

| Метод | Тип | Доступ | Сигнатура |
|---|---|---|---|
| `set_vendor_policy` | update | owner | `(VendorPolicy) → VendorPolicy`. Проверяется вместе с правилами (`validate_config`): поставщики в белом списке, у монеты есть лимит |
| `register_invoice` | update | owner | `(id : text, vendor : text, amount : nat) → Invoice` |
| `approve_invoice` | update | owner | `(text) → Invoice` |
| `reject_invoice` | update | owner | `(id : text, reason : text) → Invoice` |
| `pay_invoice` | update | owner | `(text) → Intent`. Подписывает и сразу отправляет |
| `get_invoices` | query | owner, pauser | `() → InvoicesView { policy; ledger; invoices }` |

### Сценарий 3: регулярные выплаты по таймеру

Путь проверен на тестнете в PoC (этап 5, 6 выплат); типизированная версия — [реализовано].

| Метод | Тип | Доступ | Сигнатура |
|---|---|---|---|
| `set_schedule` | update | owner | `(Schedule) → Schedule`. Только пока runner выключен; проверяется вместе с правилами |
| `schedule_enable` | update | owner | `(nat64 tick_secs) → ()`. Тик не реже 20 с |
| `schedule_disable` | update | owner | `() → ()` |
| `schedule_tick` | update | owner | `() → TickOutcome`. Один шаг вручную, тот же код, что у таймера |
| `get_schedule` | query | owner, pauser | `() → ScheduleView { timer_on; tick_secs; abs_period_now; schedule; runs }` |

`TickOutcome = variant { Busy; RunnerOff; Idle; Finished; WaitingPaused; Reconciled; Submitted; SubmitRefused; NotSigned; Error }` (поля см. `.did`). Таймер не переживает обновление кода: `post_upgrade` перезапускает его, если runner был включён.

### Удалено

`sign_send` и `sign_pool_sell` (подпись без политики, отключены ещё в PoC) удалены вместе с кодом. Тест `candid_interface_has_no_json_text_results` проверяет, что их нет в `.did`. Удалены и `testnet_status` и `testnet_address_info` (их заменили `network_status` и `address_balance`), а также `get_intent_json` и `owner` (вместо него `get_roles`).

## 4. Ошибки

```
FusionError = variant {
  Access : AccessError;          // Unauthorized { action; role } | PauserIsOwner
  Policy : Violation;            // Paused, NotAllowlisted, OverPerTx, OverDaily, NoGasReserve,
                                 // NoSwapFloor, QuoteBelowFloor, SlippageTooHigh, PayloadTooLong, ...
  Rules : RulesError;            // set_rules / set_vendor_policy / set_schedule
  Vendor : VendorViolation;      // сценарий 2
  Invoice : InvoiceError;        // сценарий 2
  Payments : PaymentsError;      // сценарий 1
  Journal : OpsError;            // InFlight { id }, NotFound, InvalidTransition
  CyclesBudget : OverBudget;
  WrongNetwork : record { expected; got };
  NodeCatchingUp;
  Rpc : text;                    // узел недоступен или ответил не так
  Signing : text;                // ошибка tECDSA или проверки подписи
  Busy : text;                   // идёт другая подпись
  InvalidArgument : text;
}
```

Правила для клиента:
- **никогда не повторять автоматически `prepare_*`, `process_payment`, `prepare_payout` и `pay_invoice`.** Безопасно повторять только `submit_intent` и `reconcile_intent`, они идемпотентны;
- `Journal(InFlight { id })` — не повод для ретрая, а повод вызвать `reconcile_intent(id)`;
- `Busy` — можно повторить позже;
- `Policy(Paused)` означает, что owner должен вызвать `resume`.

## 5. Пример вызова (dfx)

```bash
# правила из JSON-примера → Candid-текст (dfx сверяет форму с .did)
dfx canister call fusion_agent set_rules "$(python3 tools/json2candid.py examples/rules.json)"
dfx canister call fusion_agent prepare_send '("Mx…", 0 : nat32, 1_000_000_000_000_000_000 : nat, "memo")'
dfx canister call fusion_agent submit_intent '(1 : nat64)'
```

Обёртка над всеми методами — `fusion.sh`.

## 6. Клиент TypeScript [планируется]

Пакет-предложение `@deneb/fusion-client`. Строится на привязках, сгенерированных из `.did` (`dfx generate` / `didc`), и `@dfinity/agent`. Политику и кодек на TS **не переписываем**: dry-run правил и декодирование транзакций берём из WASM-сборки тех же Rust-крейтов.

```ts
// ПЛАНИРУЕТСЯ. Форма не утверждена.
const fusion = await FusionClient.connect({ canisterId, identity, network: "deneb-testnet" });
await fusion.rules.set(rules);                 // set_rules; суммы — bigint
const intent = await fusion.payments.process(1n);
await fusion.intents.submit(intent.id);
const done = await fusion.intents.waitFinal(intent.id, { pollMs: 5000, timeoutMs: 120_000 });
```

## 7. Клиент Rust [планируется]

Крейт-предложение `fusion-client` на `ic-agent`. Типы (`Rules`, `Intent`, `Address`, `CoinId`) берутся **из крейтов ядра** с feature `candid`, без копий.

## 8. Типы ядра (Rust), реальные

```rust
// minter-tx
pub type Pip = u128;  pub struct CoinId(pub u32);  pub struct Address(pub [u8; 20]);
pub enum ChainId { Mainnet /*байт 1*/, Testnet /*байт 2*/ }

// fusion-access
pub enum Role { Owner, Pauser, Anyone }
pub struct Roles<P> { pub owner: P, pub pauser: Option<P> }
impl<P: PartialEq> Roles<P> { fn role_of(&self, &P) -> Role; fn check(&self, &P, Action) -> Result<Role, AccessError>; fn set_pauser(..) }

// fusion-policy
impl Policy {
    pub fn authorize(&self, pause: PauseState, ledger: &SpendLedger, day: u64, op: Operation) -> Result<Authorization, Violation>;
    pub fn pinned_floor(&self, coin_in: CoinId, coin_out: CoinId, value_in: Pip) -> Result<Pip, Violation>;
    pub fn required_min_out(&self, coin_in: CoinId, coin_out: CoinId, value_in: Pip, quote: Pip) -> Result<Pip, Violation>;
}
pub fn validate_config(rules: &Rules, vendors: &VendorPolicy, schedule: &Schedule) -> Result<(), RulesError>;
pub struct Authorization { /* приватные поля: создаёт только Policy::authorize; не Clone */ }

// fusion-signing: единственный публичный путь к подписи
pub struct TxEnvelope { pub nonce: u64, pub chain_id: ChainId, pub gas_price: u64, pub payload: Vec<u8> }
pub enum Operation { Payout {..}, Swap {..}, Multisend { items: Vec<Transfer> } }
pub async fn sign_authorized<S: EcdsaSignerPort>(signer: &S, auth: Authorization, env: TxEnvelope) -> Result<SignedOperation, SigningError>;
pub async fn minter_address<S: EcdsaSignerPort>(signer: &S) -> Result<Address, SigningError>;
```

Подписать операцию без `Authorization` из внешнего кода нельзя: такой код не компилируется. Это проверяют `compile_fail`-доктесты в `fusion-signing`. Для тестов есть `testing::sign_tx_unchecked`, он доступен только под feature `local-signer`.

Тестнет Deneb принимает только chain id 1, поэтому адаптер использует `ChainId::Mainnet` как байт. Имя `Mainnet` здесь значит «байт 1», а не «сеть mainnet». Переименование **[планируется]**.
