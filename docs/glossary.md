# Глоссарий Deneb Fusion SDK

Единый глоссарий SDK — единственный в репозитории; комментарии в коде ссылаются на него. Если термин в коде и здесь расходятся, это ошибка: исправить надо в том же PR.

Колонка «Где» — крейт и модуль в `crates/`, либо `canister` для адаптера `canisters/fusion_agent/src/`.

## Minter Tx

| Термин | Значение | Где |
|---|---|---|
| **Address** | Адрес Minter: `Mx` + 20 байт. Это последние 20 байт keccak256 от несжатого публичного ключа без префикса `0x04` (как в Ethereum). | `minter-tx::address` |
| **CoinId**, **Pip** | Номер монеты (BIP = 0; USDTE = 1993 на тестнете Deneb). Сумма в pip, 1 монета = 10^18 pip. В коде `Pip = u128`. Протокол допускает 256 бит. | `minter-tx::tx` |
| **ChainId** | Байт сети в транзакции. Тестнет Deneb использует 1, как мейннет Minter, поэтому сети различаются только по `/status.network`. | `minter-tx::tx` |
| **TxData**, **TxType** | Тело транзакции: `Send` (0x01), `Sell` (0x02, bonding curve), `Multisend` (0x0D, пакет выплат), `SellSwapPool` (0x17, своп через пул). | `minter-tx::tx` |
| **UnsignedTx**, **SignHash** | Транзакция без подписи; 32-байтный keccak256 от RLP первых 9 полей, который подписывается. | `minter-tx::tx` |
| **SignedTx**, **tx hash** | Подписанные байты; хеш = `Mt` + sha256 от подписанных байт (хеш Tendermint, не keccak). | `minter-tx::tx` |
| **minAmountOut** | Минимальный выход свопа, который проверяет протокол (`minimum_value_to_buy`). Нижняя граница политики: `max(quote × (1 − slippage), закреплённый пол пары)`. | `minter-tx`, `fusion-policy` |

## Signing

| Термин | Значение | Где |
|---|---|---|
| **Signer port** | `EcdsaSignerPort`: единственный способ получить подпись. Возвращает `r‖s` без recovery id. | `fusion-signing` |
| **tECDSA adapter** | Реализация порта через `ecdsa_public_key` и `sign_with_ecdsa` управляющей канистры ICP. | `canister` (`lib.rs`) |
| **sign_authorized** | Единственная публичная функция подписи. Принимает `Authorization` по значению и `TxEnvelope` (nonce, chain id, gas price, payload); тело транзакции строится из авторизованной операции. | `fusion-signing` |
| **Self-check** | После подписи сервис декодирует итоговые байты и восстанавливает отправителя. Он должен совпасть с адресом канистры, иначе байты не отдаются. | `fusion-signing` |
| **Derivation path** | Путь вывода ключа в tECDSA. Адрес зависит от ключа, id канистры и пути. Путь сохраняется в stable memory при `init` и не меняется при обновлении (Key binding) | `canister`, `fusion-signing` |
| **Preflight** | Проверка только на чтение: канистра, факты снаружи (сеть, хеш модуля, controllers, nonce и баланс адреса, комиссия Send) и файл плана → отчёт GO / NO-GO по 29 правилам. Не заменяет решение оператора | `fusion-preflight`, `fusion-preflight-cli` |
| **Key binding** | Привязка канистры к ключу и derivation path. Новая канистра привязывается к сети сборки; канистра без сохранённого пути — к legacy-пути PoC. Сборка для другой сети привязку не меняет, а обновление отклоняет | `fusion-signing` |

## Policy

| Термин | Значение | Где |
|---|---|---|
| **Rules** | Всё, что правит владелец для сценария 1: **Policy** + **SplitRule**, проверяются целиком. | `fusion-policy` |
| **Policy** | Шлюз перед подписью: лимиты по монетам (с газом), белый список выплат, максимальное проскальзывание, закреплённые полы свопа, резерв газа, жёсткий потолок свопа 1000 BIP (граница стенда). Пауза приходит аргументом. | `fusion-policy::policy` |
| **Pause**, **PauseState** | Стоп-кран `Running \| Paused`. На паузе ничего не подписывается и не отправляется. Хранится отдельно от правил; новая канистра стартует на паузе. Включают owner или pauser, снимает только owner (`resume`). | `fusion-policy::policy`, `canister` |
| **Swap floor** | `SwapFloor {coin_in, coin_out, min_out_per_coin_in}`: закреплённый owner-ом минимальный курс пары. Своп без пола запрещён; котировка ниже пола отклоняется. | `fusion-policy::policy` |
| **Gas reserve** | `gas_reserve_per_tx`: BIP, которые каждая подпись резервирует в суточном лимите BIP. 0 = подпись запрещена. | `fusion-policy::policy` |
| **Multisend**, **Batch payout** | Одна транзакция Minter типа `0x0D`: несколько выплат одним nonce и одной комиссией. Политика проверяет каждого получателя (белый список, per-tx); в суточный лимит входит сумма выплат и **один** резерв газа на всю пачку (не по числу получателей). Не больше 100 получателей. | `minter-tx`, `fusion-policy`, `prepare_multisend` |
| **Transfer** | Запись `{to, coin, value}`: один получатель выплаты или элемент Multisend; тот же тип у `payouts_due`. | `fusion-policy` |
| **validate_config** | Совместная проверка `Rules`, `VendorPolicy` и `Schedule`: при смене любой части остальные должны остаться допустимыми. | `fusion-policy` |
| **Limit** | `CoinLimit {coin, per_tx, daily}`. Монета без лимита запрещена (deny by default). | `fusion-policy::policy` |
| **Allowlist** | Список адресов, которым разрешены выплаты. | `fusion-policy::policy` |
| **Slippage** | Допуск свопа относительно котировки, в bps. | `fusion-policy::policy` |
| **Operation** | То, что агент хочет подписать: `Payout{to, coin, value}` или `Swap{coin_in, value_in, coin_out, min_out, quote}`. | `fusion-policy::policy` |
| **Authorization** | Доказательство, что Operation прошла Policy. Создаётся только через `Policy::authorize`. Поля приватные, тип не `Clone`; `sign_authorized` требует её по значению, поэтому подпись без неё не компилируется. | `fusion-policy::policy` |
| **Spend** | Расход за день UTC по монете, включая резерв газа (в BIP). Пишется при подписи; отказ после подписи лимит не возвращает. | `fusion-policy::policy` |
| **Violation** | Причина отказа политики (`Paused`, `NotAllowlisted`, `CoinNotAllowed`, `ZeroValue`, `OverPerTx`, `OverDaily`, `SwapOverHardCap`, `SlippageTooHigh`, `NoMinAmountOut`, `NoGasReserve`, `NoSwapFloor`, `QuoteBelowFloor`, `Overflow`). | `fusion-policy::policy` |
| **SplitRule**, **Share**, **Threshold** | Монета выплат, доли в bps (сумма 10 000), минимальное накопление для выплаты. | `fusion-policy::split` |
| **bps** | Базисный пункт: 10 000 = 100 %. | `fusion-policy` |
| **VendorPolicy**, **Vendor** | Сценарий 2. Монета оплаты, список поставщиков с суточным и месячным бюджетом, общие бюджеты, порог одобрения. | `fusion-policy::vendors` |
| **Vendor budget** | Сумма, которую можно заплатить поставщику за день или бюджетный месяц (30 дней времени IC). | `fusion-policy::vendors` |
| **Schedule**, **Recipient**, **ShareKind** | Сценарий 3. Монета, длина периода, пул, потолок периода, получатели (`Fixed` или `ShareBps`), максимум периодов. | `fusion-policy::schedule` |
| **Period cap** | Жёсткий потолок всего, что оплачено или в пути за один период. | `fusion-policy::schedule` |

## Ops / Payments

| Термин | Значение | Где |
|---|---|---|
| **Intent** | Одна подписанная операция в журнале: `Prepared → Submitted → Confirmed \| Failed \| Unknown`, плюс открытые `Rejected`, `Superseded` и конечный `Dropped`; `Failed` тоже открыт. Один в пути на адрес. Повторная отправка = те же байты. | `fusion-ops::journal` |
| **Final status** | `Confirmed` или `Dropped` (nonce занят другой успешной транзакцией). `Failed` не конечный: Minter не двигает nonce при ошибке. Только он двигает книги. | `fusion-ops::journal` |
| **Rejected** | CheckTx отклонил отправку. Не конечный: подписанные байты не истекают и могут попасть в блок. Не блокирует новый nonce, книги не двигает. | `fusion-ops::journal` |
| **Superseded** | Владелец отказался от Intent через `abandon_intent`. Не конечный, по той же причине. | `fusion-ops::journal` |
| **Dropped** | Конечный: тот же nonce занят другой транзакцией журнала в блоке, эти байты попасть в блок уже не могут. | `fusion-ops::journal` |
| **ReconcileConflict** | Цепь противоречит проведённому конечному статусу. Статус не меняется, агент встаёт на паузу. | `fusion-ops::journal` |
| **Journal** | Журнал всех Intent. | `fusion-ops::journal` |
| **In flight** | Intent в статусе `Prepared`, `Submitted` или `Unknown`: он ещё может попасть в блок, новый nonce создавать нельзя. | `fusion-ops::journal` |
| **Reconcile** | Сверка Intent с цепью по хешу. Никогда не создаёт новый nonce. | `fusion-ops::journal`, `canister` |
| **Canonical result** | Короткий детерминированный результат ответа узла Minter. Одна и та же функция работает в `transform` outcall и в update-вызове. | `fusion-ops::canonical` |
| **Payment** | Входящий перевод (успешный `Send` в монете приёма на адрес агента). `Received → Swapping → Swapped`. Дедуп по хешу. | `fusion-ops::payments` |
| **Intake** | Обнаружение платежей: скан окна через `/transactions` или заявка по хешу через `/transaction/{hash}`. | `fusion-ops::payments`, `canister` |
| **Accrual** | Доля партнёра из обменянных платежей, ещё не выплаченная. | `fusion-ops::payments` |
| **Payout** | Отправка накопленного партнёру. | `fusion-ops::payments` |
| **Invoice** | Сценарий 2. Счёт: `Open → Paying → Paid` или `Rejected`. Id уникален (платится один раз). | `fusion-ops::invoices` |
| **Approval** | Одобрение владельцем счёта выше порога. | `fusion-ops::invoices` |
| **Run** | Сценарий 3. Выплата одному получателю за один период: `Pending → InFlight → Paid` или `Skipped`. | `fusion-ops::runs` |
| **Runner**, **Tick** | Исполнитель расписания на таймере ICP и один его шаг. | `fusion-ops::runs`, `canister` |

## Cycles

| Термин | Значение | Где |
|---|---|---|
| **Cycles** | Топливо ICP. Подпись и HTTPS outcall стоят cycles. | — |
| **CyclesBudget** | Суточный лимит cycles на подписи и outcalls. 0 = ничего нельзя. | `fusion-ops::cycles` |
| **CostSample** | Измеренная стоимость и задержка одного вызова (дельта баланса после возврата излишка). | `fusion-ops::cycles` |
| **Meter** | Адаптерный замер до и после вызова. | `canister` |
| **TC** | Триллион cycles. 1 TC = 1 XDR ≈ $1,3 (по курсу этапа 4). | — |

## Роли и ключи

| Термин | Значение | Где |
|---|---|---|
| **Owner** | Principal, который установил канистру. Может всё. | `fusion-access`, `canister` |
| **Pauser** | Необязательный principal, которого назначает, меняет и снимает только owner (по умолчанию нет). Может только включить паузу и читать закрытые query. Не может снять паузу, менять правила, двигать средства. Не равен owner. Роль общая, не закреплена за какой-либо организацией. | `fusion-access` |
| **Role**, **Action** | `Role {Owner, Pauser, Anyone}`; `Action {Pause, Resume, Configure, Operate, SetPauser, ReadPrivate, ReadPublic}`; таблица прав `allowed`. | `fusion-access` |
| **Controller** | Principal, который может обновить код канистры (уровень ICP, не Fusion). | ICP |
| **test_key_1**, **key_1** | Ключи tECDSA на ICP. `test_key_1` — тестовый (10 B cycles за подпись), `key_1` — продакшен (26,15 B). Адрес Minter у каждого свой. | ICP |
| **Exposed public key** | Публичный ключ адреса стал известен, если с него была подпись. | — |

## Сети

| Термин | Значение |
|---|---|
| **Deneb testnet** | Тестнет Minter у Deneb. `/status.network == "minter-deneb-testnet-1"`. Chain id = 1. Прогоны v0.1 собирались с `EXPECTED_NETWORK` равным этому имени. |
| **Local replica** | Локальная реплика dfx. Её `key_1` детерминирован: адрес — публичный тестовый ключ. |
