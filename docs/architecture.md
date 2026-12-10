# Архитектура

Принципы: DDD, одно общее ядро, копий нет. Кодек Minter, правила и журнал существуют в одном месте (Rust-крейты). Канистра, клиенты и тесты берут их оттуда же. Каждый крейт отвечает за один ограниченный контекст.

## 1. Общая схема

```mermaid
flowchart TD
  Owner[Владелец: правила и стоп] --> Canister
  Timer[Таймер ICP] --> Canister
  Agent[ИИ-агент: только предлагает] --> Canister
  subgraph Canister[Канистра ICP: адаптеры]
    A1[Owner-проверка и вызовы]
    A2[tECDSA adapter]
    A3[Minter RPC adapter: HTTPS outcalls]
  end
  Canister --> Core
  subgraph Core[Общее ядро: Rust-крейты]
    P[Policy]
    O[Ops и Payments]
    S[Signing]
    T[Minter Tx]
    C[Cycles]
  end
  A2 --> ICP[ICP threshold ECDSA]
  A3 --> Node[Узел Minter: тестнет Deneb]
  Node --> Chain[Minter]
```

Канистра — слой инфраструктуры. Она не принимает бизнес-решений: получает факты (outcalls), передаёт их в домен и подписывает только то, что вернул домен.

## 2. Ограниченные контексты

| Контекст | Крейт / модуль | Слой | Что решает | IO |
|---|---|---|---|---|
| **Minter Tx** | `minter-tx` | Домен | Кодек: RLP, `Send`/`Sell`/`Multisend`/`SellSwapPool`, sign hash, сборка `(v,r,s)` из `(r,s)` (low-S, поиск recovery id), адрес, декодер, восстановление отправителя | нет |
| **Signing** | `fusion-signing` | Приложение | Порт `EcdsaSignerPort`; `sign_authorized(Authorization, TxEnvelope)` — единственная публичная подпись, с самопроверкой отправителя | через порт |
| **Policy** | `fusion-policy` | Домен | Можно ли подписать: `Policy::authorize` (лимиты с газом, белый список, полы свопа); как делить платёж: `SplitRule`; правила сценариев 2 и 3: `VendorPolicy`, `Schedule`; совместная проверка `validate_config` | нет, время и `PauseState` передаёт вызывающий |
| **Access** | `fusion-access` | Домен | Кто что может: `Role`, `Action`, таблица `allowed`, `Roles<P>` (owner, pauser). Тип principal — параметр, крейт не знает IC | нет |
| **Ops / Payments** | `fusion-ops` (`journal`, `canonical`, `payments`, `invoices`, `runs`) | Приложение | Журнал намерений и nonce, дедуп, жизненный цикл платежей, счетов и выплат по расписанию, разбор ответов узла | нет |
| **Cycles** | `fusion-ops::cycles` | Приложение | Суточный бюджет cycles и замеры стоимости | нет |
| *Адаптер* | `canisters/fusion_agent` | Инфраструктура | tECDSA, outcalls, таймер, проверка роли, Candid-интерфейс, стабильная память | да |

Замечание. **Cycles** сейчас модуль внутри `fusion-ops`, хотя это отдельный контекст без связей с остальным. В SDK его логично вынести в крейт `fusion-cycles` **[планируется]**. Ops и Payments сейчас в одном крейте. Разделить на «Ops» (журнал, ответы узла) и «Payments» (платежи, счета, выплаты по расписанию) нужно, когда появится третий потребитель журнала. Решение — открытый вопрос.

### Зависимости крейтов (факт из `Cargo.toml`)

```mermaid
flowchart LR
  tx[minter-tx]
  pol[fusion-policy] --> tx
  sign[fusion-signing] --> pol
  sign --> tx
  acc[fusion-access]
  ops[fusion-ops] --> pol
  ops --> tx
  can[fusion_agent canister] --> sign
  can --> acc
  can --> ops
  can --> pol
  can --> tx
```

Циклов нет. `minter-tx` не знает ни о IC, ни о политике. `fusion-signing` зависит от `fusion-policy`, потому что принимает `Authorization`. Candid-derive в доменных крейтах включается необязательной feature `candid`; без неё домен не зависит от IC. Канистра включает `candid`, и `.did` генерируется прямо из доменных типов — копий типов для интерфейса нет.

## 3. Карта контекстов

```mermaid
flowchart LR
  T[Minter Tx]
  S[Signing]
  P[Policy]
  O[Ops / Payments]
  C[Cycles]
  N[(Узел Minter API v2)]
  I[(ICP: tECDSA, outcalls)]
  T ---|общее ядро типов: Address, CoinId, Pip| P
  T ---|общее ядро типов| O
  T ---|общее ядро типов| S
  O -->|потребитель: SplitRule, Schedule, Authorization| P
  O -.->|ACL: canonical.rs| N
  S -.->|ACL: порт| I
  C -.->|публикует CostSample| O
```

| Связь | Тип | Как |
|---|---|---|
| Minter Tx ↔ остальные | **Shared kernel** | Типы `Address`, `CoinId`, `Pip` общие. Изменять только вместе с вектором-тестом против JS SDK и Go SDK. |
| Ops → Policy | **Customer / Supplier** | Ops использует `SplitRule` и `Schedule`. Policy не знает об Ops. |
| Ops → узел Minter | **Anti-corruption layer** | `canonical.rs` сводит сырой HTTP-ответ к маленькому значению. Те же функции работают в `transform` каждой реплики. Протокол Minter не протекает в домен. |
| Signing → ICP | **Anti-corruption layer** | Порт `EcdsaSignerPort` скрывает управляющую канистру ICP. В тестах вместо неё локальный ключ (фича `local-signer`, в канистру не попадает). |
| Cycles → Ops | **Published language** | `CostSample` и `OverBudget`. Cycles ничего не знает о платежах. |

Терминология общая, глоссарий один: [glossary.md](glossary.md).

## 4. Путь подписи (единственный)

Любая подпись идёт через `prepare_authorized_inner` в `agent.rs`, а он вызывает `fusion_signing::sign_authorized`. Другого пути нет: методы этапа 1 (`sign_send`, `sign_pool_sell`) и их код удалены.

```mermaid
sequenceDiagram
  participant U as Владелец или таймер
  participant C as Канистра
  participant P as Policy
  participant J as Journal
  participant R as Узел Minter
  participant E as tECDSA
  U->>C: prepare_*
  C->>C: проверка роли (fusion-access)
  C->>P: authorize (без IO, быстрый отказ)
  P-->>C: Authorization или Violation
  C->>C: signing lock
  C->>J: нет Intent в пути?
  C->>R: GET /status
  R-->>C: network == minter-deneb-testnet-1, не catching_up
  C->>R: GET /address: nonce
  C->>P: authorize ещё раз (последний синхронный шаг)
  C->>E: sign_authorized → sign_with_ecdsa(sign hash)
  E-->>C: r, s
  C->>C: самопроверка: sender == адрес канистры
  C->>P: записать Spend (значение + резерв газа)
  C->>J: Prepared, tx hash, байты
  U->>C: submit_intent
  C->>R: POST /send_transaction (те же байты)
  U->>C: reconcile_intent
  C->>R: GET /transaction/{hash}
```

Порядок проверок `Policy::authorize`: пауза → нулевое значение → белый список (для выплат) → лимит монеты есть → per-tx → резерв газа задан → суточный (с газом) → для свопа потолок 1000 BIP, `minAmountOut > 0`, у пары есть пол, котировка не ниже пола, `minAmountOut ≥ max(пол проскальзывания, пол пары)`.

Гарантия типовая. `Authorization` создаёт только `Policy::authorize`; поля приватные, тип не `Clone`. `sign_authorized` принимает её по значению и сам строит тело транзакции из авторизованной операции, поэтому подписать «не то» нельзя. Функция подписи без авторизации приватна; для тестов есть `testing::sign_tx_unchecked` под feature `local-signer` (в канистру не попадает). Доктесты `compile_fail` проверяют, что внешний код без `Authorization` не компилируется.

Почему вторая проверка. Между первой проверкой и подписью есть `await` (outcalls). За это время другой вызов мог потратить лимит. Блокировка подписи (`SigningLock`) и повторная проверка без `await` перед tECDSA закрывают эту гонку. Счётчик `signatures_issued` считает каждый запрос подписи и служит доказательством, что отказ ничего не подписал.

## 5. Конечные автоматы

### Intent (журнал)

```mermaid
stateDiagram-v2
  [*] --> Prepared
  Prepared --> Submitted: node принял
  Prepared --> Rejected: отказ CheckTx при отправке
  Prepared --> Unknown: ошибка транспорта
  Submitted --> Confirmed: в блоке, code 0
  Submitted --> Failed: в блоке, code != 0
  Submitted --> Unknown: ошибка транспорта
  Unknown --> Confirmed: reconcile
  Unknown --> Failed: reconcile, в блоке с ошибкой
  Unknown --> Superseded: abandon при неиспользованном nonce
  Rejected --> Confirmed: старые байты всё-таки попали в блок
  Superseded --> Confirmed: старые байты всё-таки попали в блок
  Failed --> Confirmed: те же байты отправлены снова и прошли
  Rejected --> Dropped: nonce занят другой транзакцией журнала
  Superseded --> Dropped: nonce занят другой транзакцией журнала
  Unknown --> Dropped: nonce занят другой транзакцией журнала
  Failed --> Dropped: nonce занят другой транзакцией журнала
  Confirmed --> [*]
  Dropped --> [*]
```

Конечные статусы — только `Confirmed` и `Dropped`. Подписанная транзакция Minter не истекает, поэтому `Rejected`, `Superseded` и `Failed` открыты: они не блокируют новый nonce, но книги (выплата, счёт, период) не двигаются, пока статус не станет конечным. `Failed` (в блоке, code ≠ 0) тоже открыт: Minter двигает nonce только при успешной транзакции, байты остаются годными, и их можно отправить снова (`submit_intent`). `Dropped` ставится только если тот же nonce занят **другой** транзакцией журнала, прошедшей успешно (`Confirmed`); провалившаяся nonce не занимает. Бюджеты трат и поставщиков при `Failed` не возвращаются. Подписывать за адрес может только канистра, поэтому все транзакции этого nonce есть в журнале, и доказательство не зависит от задержки индекса узла. Если цепь противоречит уже проведённому конечному статусу, это `ReconcileConflict`: статус не меняется, агент встаёт на паузу.

Правила: (1) один Intent в пути на адрес; (2) подписали один раз, храним байты, повторная отправка = те же байты и тот же хеш; (3) тайм-аут или расхождение → `Unknown`, сверка по хешу, **никогда** автоматического повтора с новым nonce. Отказ при повторной отправке не считается провалом: возможно, первая копия уже в блоке, поэтому `Unknown`.

### Payment (сценарий 1)

```mermaid
stateDiagram-v2
  [*] --> Received: intake (дедуп по хешу)
  Received --> Swapping: process_payment
  Swapping --> Swapped: swap Confirmed, доли в Accrual
  Swapping --> Received: swap Dropped
  Swapped --> [*]
```

Accrual: `accrued` → при выплате `pending{intent}` → `Confirmed`: `paid`; `Dropped`: обратно в `accrued`; `Failed` держит `pending`. Порог выплаты проверяется до подписи.

### Invoice (сценарий 2)

```mermaid
stateDiagram-v2
  [*] --> Open: register_invoice (id уникален)
  Open --> Open: approve_invoice, если выше порога
  Open --> Rejected: reject_invoice
  Open --> Paying: pay_invoice
  Paying --> Paid: Confirmed
  Paying --> Open: Dropped (не Failed: те же байты ещё могут пройти)
  Paid --> [*]
```

### Run (сценарий 3)

```mermaid
stateDiagram-v2
  [*] --> Pending: новый период
  Pending --> InFlight: подписано
  InFlight --> Paid: Confirmed
  InFlight --> Pending: Dropped (до 3 попыток)
  Pending --> Skipped: период закончился, потолок периода, 3 попытки
  Paid --> [*]
```

Назад не доплачиваем: невыполненные Run прошлых периодов закрываются как `Skipped`.

## 6. Границы адаптера

Адаптер знает про ICP, домен — нет. Что находится в `canisters/fusion_agent/src/`:

| Файл | Роль |
|---|---|
| `lib.rs` | Состояние, `init`/`pre_upgrade`/`post_upgrade`, роли (`get_roles`, `set_pauser`, `pause`, `resume`), tECDSA-адаптер порта, адрес и публичный ключ, `export_candid!` |
| `api.rs` | Candid-записи ответов (`AgentStateView`, `ScanResult`, `TickOutcome`, …) |
| `error.rs` | `FusionError` — типизированные ошибки интерфейса |
| `node.rs` | Outcalls к узлу (`transform_minter`), проверка сети, `submit_intent`, `reconcile_intent`, `abandon_intent`, журнал |
| `agent.rs` | Путь подписи, правила, intake, своп и выплаты, бюджет cycles |
| `scenarios.rs` | Сценарий 2 (счета) и сценарий 3 (расписание и таймер) |

**Для SDK [планируется]:** вынести из адаптера в крейт каркаса канистры порты `RpcPort` (HTTP к узлу), `ClockPort`, `StoragePort`. Тогда любой проект на SDK подключает свои правила, а не форкает `fusion_agent`. Сейчас `fusion_agent` — рабочий референс, не библиотека.

## 7. Что осталось в адаптере вместо домена (долг)

- Хранение состояния — JSON-текст в stable memory при `pre_upgrade`. При крупном состоянии или сбое в `pre_upgrade` это риск потери. Нужны stable structures ([roadmap.md](roadmap.md)).
- RPC-узел и имя сети — обязательные параметры сборки (`RPC_BASE`, `EXPECTED_NETWORK`). Часть констант зашита в код: `gas_price = 1`, лимит ответа outcall 8 000 байт (40 000 для скана), страница скана 20. В SDK они должны стать конфигурацией при `init`, но проверка имени сети должна остаться обязательной.
- Потолок свопа 1000 BIP — граница тестового стенда, а не продуктовое правило. Не редактируется через правила. В SDK должен стать параметром сборки или правилом.
