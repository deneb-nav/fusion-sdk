# Правила (Policy): схемы JSON и поведение

Правила — единственное, что владелец правит. Они живут в канистре, а не в клиенте. Канистра принимает их как типизированные Candid-записи (`Rules`, `VendorPolicy`, `Schedule` в `.did`) и проверяет доменом (`fusion-policy`) до сохранения. JSON ниже — это сериализация `serde` тех же Rust-типов: в таком виде лежат примеры в `examples/`, а `tools/json2candid.py` переводит их в Candid-текст для `dfx`. Имена полей в JSON и в Candid совпадают.

Статус: `Rules` (Policy + SplitRule), `VendorPolicy`, `Schedule`, закреплённые полы свопа, резерв газа и роль pauser **[реализовано]**; реестр токенов и задержка вывода **[планируется]** (§6).

## 1. Соглашения

| Тип | Формат в JSON |
|---|---|
| `Address` | строка `"Mx…"` (20 байт hex) |
| `CoinId` | число (BIP = 0; USDTE = 1993 на тестнете Deneb) |
| `Pip` | **целое число** pip (1 монета = 10^18 pip). `1000 BIP` = `1000000000000000000000`. В Candid — `nat` |
| bps | целое, 10 000 = 100 % |
| enum с данными | внешний тег: `{"Fixed": 123}`, `{"ShareBps": 5000}` |

⚠ Целое выше 2^53 не помещается в `Number` JavaScript. Через Candid суммы приходят как `bigint`; если работаете с JSON-примерами, разбирайте их BigInt-совместимым парсером.

## 2. `Rules` (сценарий 1) [реализовано]

```json
{
  "policy": {
    "limits": [
      { "coin": 0,    "per_tx": 1000000000000000000000, "daily": 5000000000000000000000 },
      { "coin": 1993, "per_tx": 20000000000000000,      "daily": 50000000000000000 }
    ],
    "payout_allowlist": [
      "Mx8cd6c7d8f4af2de8368651dd9698f303461d4d76",
      "Mx3831ded9f914970c7b7e422b50119935fe734c97"
    ],
    "max_slippage_bps": 300,
    "swap_floors": [
      { "coin_in": 0, "coin_out": 1993, "min_out_per_coin_in": 70000000000000 }
    ],
    "gas_reserve_per_tx": 250000000000000000000,
    "max_payload_bytes": 32
  },
  "split": {
    "payout_coin": 1993,
    "shares": [
      { "to": "Mx8cd6c7d8f4af2de8368651dd9698f303461d4d76", "bps": 7000 },
      { "to": "Mx3831ded9f914970c7b7e422b50119935fe734c97", "bps": 3000 }
    ],
    "threshold": 5000000000000000
  }
}
```

Это `examples/rules.json`: тестовые партнёры; лимиты BIP 1000/5000 и USDTE 0,02/0,05 за сделку/сутки; пол свопа BIP→USDTE — 0,00007 USDTE за 1 BIP; резерв газа 250 BIP на подпись; payload до 32 байт; порог выплаты 0,005 USDTE. Значения пола и резерва — пример для тестнета; свои ставьте по текущему курсу и комиссиям.

### Поля `policy`

| Поле | Тип | Смысл |
|---|---|---|
| `limits[]` | `{coin, per_tx, daily}` | Лимит монеты. **Монета без лимита запрещена** (deny by default). `per_tx` — максимум одной операции (без газа); `daily` — максимум за сутки UTC, **включая резерв газа** для BIP. Лимит BIP обязателен, раз газ платится в BIP |
| `payout_allowlist[]` | `Address` | Выплаты (`Send`) только на эти адреса |
| `max_slippage_bps` | u32 | Допуск свопа к котировке; `< 10000` |
| `swap_floors[]` | `{coin_in, coin_out, min_out_per_coin_in}` | Закреплённый owner-ом минимальный курс пары: не меньше `min_out_per_coin_in` pip `coin_out` за 1 целую монету `coin_in`. **Своп пары без пола запрещён.** Защищает `minAmountOut` от заниженной котировки узла. Необязательное в JSON (по умолчанию пусто = свопы запрещены) |
| `gas_reserve_per_tx` | Pip | Резерв газа в BIP на каждую подпись, учитывается в суточном лимите BIP. `0` — подпись запрещена. Необязательное в JSON (по умолчанию 0) |
| `max_payload_bytes` | u32 | Самый длинный payload, который агент подпишет, байт; не больше 1024 (`MAX_PAYLOAD_BYTES`, иначе `set_rules` отвечает `PayloadCap`). Комиссия растёт с длиной payload, поэтому лимит ставят такой, чтобы комиссия Send на этой длине была ≤ `gas_reserve_per_tx`. Необязательное в JSON (по умолчанию 0 = только пустой payload) |

Паузы в правилах нет: стоп-кран — отдельное состояние (`pause` / `resume`, см. [api.md](api.md) §2). Старый JSON с полем `"paused"` принимается, поле игнорируется.

### Поля `split`

| Поле | Смысл |
|---|---|
| `payout_coin` | монета, в которую меняется платёж и в которой платим партнёрам |
| `shares[]` | доли `{to, bps}`; сумма ровно 10 000; пустой список = выплаты не настроены |
| `threshold` | партнёру платим, когда накоплено `≥ threshold` (экономит комиссии на мелочи) |

### Как считается

- **Пол `minAmountOut`:** `required = max(slippage_floor, pinned)`, где `slippage_floor = quote × (10000 − max_slippage_bps) / 10000`, а `pinned = value_in × min_out_per_coin_in / 10^18` (`mul_div` без переполнения, с 256-битным запасным путём). Пример: при 300 bps и котировке 23 145 996 060 202 962 pip пол проскальзывания = 22 451 616 178 396 873 pip (тест `swap_cap_and_slippage`). Если `quote < pinned` — отказ `QuoteBelowFloor` (тест `lowered_rpc_quote_is_caught_by_the_pinned_floor`). Своп с `min_out` ниже `required` или равным нулю отклоняется.
- **Газ:** при подписи в расход BIP за сутки пишется `gas_reserve_per_tx` (и значение, если операция в BIP). Тест `gas_counts_into_the_daily_limit`.
- **Деление платежа:** каждой доле — `amount × bps / 10000` вниз; остаток (меньше числа долей в pip) добавляется **первой** доле, поэтому сумма точная и результат детерминирован.
- **Сутки:** `day = time / 86400 с` по времени IC (UTC). Расход пишется в момент подписи и **не возвращается**, если транзакцию позже отклонил узел. Это консервативно.
- **Потолок свопа 1000 BIP** (`HARD_MAX_SWAP_BIP_PIP`) — граница тестового стенда, в правилах не редактируется.

### Проверки `set_rules` (`Rules::validate` + `validate_config`)

| Ошибка (`RulesError`) | Когда |
|---|---|
| `Slippage(n)` | `max_slippage_bps ≥ 10000` |
| `PerTxAboveDaily(coin)` | `per_tx > daily` |
| `DuplicateCoin(coin)` | две записи лимита для монеты |
| `SharesSum(n)` | сумма долей ≠ 10 000 |
| `ZeroShare(addr)` | доля 0 bps |
| `DuplicateShare(addr)` | адрес дважды |
| `ShareNotAllowlisted(addr)` | получатель доли не в `payout_allowlist` |
| `PayoutCoinWithoutLimit(coin)` | при непустых долях у `payout_coin` нет лимита |
| `PayloadCap(n)` | `max_payload_bytes > 1024` (`MAX_PAYLOAD_BYTES`) |
| `Invalid("vendor policy: …")` | новые правила ломают текущую `VendorPolicy` (поставщик выпал из белого списка, у монеты нет лимита) |
| `Invalid("schedule: …")` | новые правила ломают текущее `Schedule` (получатель выпал, сумма выше `per_tx`) |

Те же `validate_config` вызываются в `set_vendor_policy` и `set_schedule`: три части конфигурации проверяются всегда вместе. Тесты `removing_a_vendor_from_the_allowlist_is_refused`, `removing_a_recipient_or_a_limit_is_refused`, `set_rules_revalidates_vendor_policy_and_schedule`.

### Порядок отказов при подписи (`Policy::authorize`)

| # | Проверка | `Violation` | Текст |
|---|---|---|---|
| 1 | пауза | `Paused` | `agent is paused` |
| 2 | значение 0 | `ZeroValue` | `zero value` |
| 3 | адрес в белом списке (только выплата) | `NotAllowlisted` | `payout address Mx… is not in the allowlist` |
| 4 | у монеты есть лимит | `CoinNotAllowed` | `coin N has no limit (deny by default)` |
| 5 | `value ≤ per_tx` | `OverPerTx` | `coin N: value V > per-tx limit L` |
| 6 | `gas_reserve_per_tx > 0`, у BIP есть лимит | `NoGasReserve`, `CoinNotAllowed` | `gas_reserve_per_tx is 0 (deny by default)` |
| 7 | расход за сутки + значение (+ газ для BIP) `≤ daily`; для другой монеты ещё расход BIP + газ `≤ daily` BIP | `OverDaily` | `coin N: spent today S + V > daily limit L` |
| 8 | своп: `≤ 1000 BIP` (если продаём BIP) | `SwapOverHardCap` | `swap V > hard cap C (1000 BIP)` |
| 9 | своп: `min_out ≠ 0` | `NoMinAmountOut` | `swap without minAmountOut (0) is not allowed` |
| 10 | своп: у пары есть пол | `NoSwapFloor` | `swap A→B has no price floor (deny by default)` |
| 11 | своп: `quote ≥ pinned` | `QuoteBelowFloor` | `quote Q < pinned floor F` |
| 12 | своп: `min_out ≥ max(slippage_floor, pinned)` | `SlippageTooHigh` | `minAmountOut M < allowed floor F` |

Пауза проверяется аргументом `PauseState`, а не полем правил.

### Multisend (пакет выплат)

Метод `prepare_multisend(vec Transfer, payload)`. Одна подпись, один nonce, тип транзакции `0x0D`.

- Каждый элемент: значение > 0, адрес в белом списке, у монеты есть лимит, `value ≤ per_tx`. Один получатель вне списка отклоняет всю пачку (ничего не подписывается).
- Суточный лимит: сумма значений по монетам **плюс один** `gas_reserve_per_tx` на всю пачку, не на каждого получателя. Тесты `multisend_checks_each_recipient_and_counts_gas_once`, `multisend_rejects_a_non_allowlisted_recipient`.
- Пустая пачка и больше 100 получателей отклоняются (`EmptyBatch`, `TooManyRecipients`).
- Если получатель есть в `VendorPolicy`, его бюджеты проверяются по всей пачке сразу (`VendorPolicy::check_operation` → `check_batch`): два платежа одному поставщику в одной транзакции не обходят суточный бюджет. После подписи все элементы-поставщики записываются в `VendorLedger` (`record_operation`), поэтому следующая пачка видит уже потраченное.
- То же для любой отправки поставщику: счёт, ручной `prepare_send`, выплата, период расписания. Бюджеты проверяются до подписи и ещё раз после awaits.
- `per_tx` проверяется на каждый элемент, а не на сумму пачки: одна пачка может перевести до `min(daily, 100 × per_tx)`. Отдельного `per_tx_batch` в v0.1 нет.
- Payload не длиннее `max_payload_bytes` (отказ `PayloadTooLong`; подписант проверяет тот же лимит из `Authorization`): комиссия растёт с длиной payload, а `gas_reserve_per_tx` фиксирован.


Ровно на суточном лимите разрешено; новые сутки сбрасывают расход.

### Что нужно знать про `set_rules`

- **Заменяет всё целиком.** Паузу не трогает: стоп и возобновление — только `pause` и `resume`.
- Расход за сутки (`Spend`) при смене правил не сбрасывается.
- `set_rules` проверяет `Rules` вместе с текущими `VendorPolicy` и `Schedule`. Чтобы убрать поставщика или получателя из белого списка, сначала уберите его из `VendorPolicy` или `Schedule`, потом из правил.
- `set_rules` не трогает паузу.

## 3. `VendorPolicy` (сценарий 2: оплата услуг) [реализовано]

```json
{
  "coin": 0,
  "vendors": [
    { "address": "Mx8cd6c7d8f4af2de8368651dd9698f303461d4d76", "name": "host", "daily": 5000000000000000000,  "monthly": 20000000000000000000 },
    { "address": "Mx3831ded9f914970c7b7e422b50119935fe734c97", "name": "api",  "daily": 15000000000000000000, "monthly": 30000000000000000000 }
  ],
  "total_daily":   20000000000000000000,
  "total_monthly": 40000000000000000000,
  "approval_threshold": 10000000000000000000
}
```

Это `examples/vendors.json`: оплата в BIP; бюджеты 5/20 BIP у `host`, 15/30 у `api`; общий 20 за день и 40 за месяц; счёт выше 10 BIP ждёт одобрения.

| Поле | Смысл |
|---|---|
| `coin` | единственная монета оплаты счетов |
| `vendors[]` | белый список поставщиков с бюджетами. Пустой — платить некому |
| `total_daily`, `total_monthly` | общий бюджет на всех поставщиков |
| `approval_threshold` | счёт строго больше порога ждёт `approve_invoice`. 0 — одобрение выключено |

«Месяц» бюджета — 30 дней времени IC (`day / 30`), не календарный. Календарь — дело интерфейса.

Проверки `set_vendor_policy` (`RulesError::Invalid(текст)`): дубликат поставщика; поставщик не в `payout_allowlist`; `daily > monthly` у поставщика; имя пустое или длиннее 64 байт; `total_daily > total_monthly`; у монеты нет лимита в базовой политике.

Отказы бюджета (`VendorViolation`): `UnknownVendor`, `WrongCoin`, `ZeroAmount`, `OverVendorDaily`, `OverVendorMonthly`, `OverTotalDaily`, `OverTotalMonthly`. Оплата счёта проходит **обе** цепочки: бюджеты поставщика и базовую `Policy::authorize`.

**Счёт (`Invoice`):** id — 1–32 символа `[A-Za-z0-9_.-]`, уникален и не принимается повторно даже с другой суммой. Платится один раз: `Paying` блокирует вторую подпись, `Paid` — конечное состояние. Неудача возвращает счёт в `Open`.

## 4. `Schedule` (сценарий 3: регулярные выплаты) [реализовано]

```json
{
  "coin": 0,
  "period_secs": 420,
  "pool": 10000000000000000000,
  "period_cap": 8000000000000000000,
  "recipients": [
    { "to": "Mx8cd6c7d8f4af2de8368651dd9698f303461d4d76", "kind": { "Fixed": 2000000000000000000 } },
    { "to": "Mx3831ded9f914970c7b7e422b50119935fe734c97", "kind": { "ShareBps": 5000 } }
  ],
  "max_periods": 3
}
```

Это `examples/schedule.json`: период 7 минут (для теста), пул 10 BIP, потолок 8 BIP за период; первый получает фиксированные 2 BIP, второй 50 % пула = 5 BIP; максимум 3 периода.

| Поле | Смысл |
|---|---|
| `coin` | монета выплат |
| `period_secs` | длина периода, не меньше 60 с. Период = `floor(время / period_secs)` |
| `pool` | сумма, которую делят получатели `ShareBps` |
| `period_cap` | потолок всего оплаченного или в пути за период |
| `recipients[]` | `Fixed(pip)` или `ShareBps(bps)` |
| `max_periods` | runner сам выключается после этого числа периодов. 0 — не запускается |

Проверки `set_schedule`: период ≥ 60 с; нет дубликатов получателей; все в `payout_allowlist`; суммы не нулевые; сумма `ShareBps` ≤ 10 000; **итог за период ≤ `period_cap`**; у монеты есть лимит; каждая выплата ≤ `per_tx`. Изменить расписание можно только пока runner выключен.

Поведение runner: Run создаются в начале периода; неуспешный Run повторяется до 3 раз; период закончился — Run закрывается как `Skipped` (без доплаты); выплата, которая превысила бы `period_cap`, пропускается. Каждая выплата всё равно проходит `Policy::authorize` (пауза, белый список, лимиты, резерв газа) и бюджет cycles.

## 5. Бюджет cycles

Это не правило денег, но правило владельца: `set_cycles_budget(nat)` — максимум cycles в сутки на подписи и outcalls. 0 — ничего нельзя. Перед каждым вызовом в бюджет должен помещаться худший случай (прикреплённые cycles), после — записывается реальная стоимость. См. [costs.md](costs.md).

## 6. Планируется (в коде нет)

Роль «только пауза» уже реализована (pauser, см. [api.md](api.md) §2).


| Что | Откуда | Зачем |
|---|---|---|
| Реестр токенов (по умолчанию DUSD и BIP) | концепция | Монета вне реестра не принимается и не меняется. Сейчас роль реестра играет `limits` |
| `max_ops_per_window` | концепция | Ограничение числа операций |
| Задержка крупного вывода, восстановление доступа | концепция (сейф) | Сценарий «сейф», не входит в PoC |
| Второй источник котировки свопа; учёт фактической комиссии вместо резерва | SDK v0.1 | Сейчас защита — закреплённый пол пары и консервативный резерв газа |
| Отложенное применение изменений правил, журнал изменений | PoC | Защита от немедленного расширения белого списка и снятия паузы |
| Ключ на мерчанта (derivation path) | PoC | Свой адрес у каждого клиента |
