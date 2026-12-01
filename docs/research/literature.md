> Compiled 2026-12-01 from public sources (web search, papers and repositories linked below); in Russian; not KallBet measurements.

# Обзор литературы: прогноз победителя матчей pro Counter-Strike (CS:GO/CS2) и смежных киберспортивных дисциплин

Дата: 2026-12-01. Ссылки на страницы букмекерских коэффициентов не использовались. Цифры по каждому источнику я сверил с полным текстом (PDF или arXiv), если не указано, что смотрел только аннотацию или вторичный пересказ.

---

## 1. Таблица источников

Обозначения в колонке «Протокол»: **WF** означает walk-forward или хронологический сплит, **RS** — случайный сплит или CV с перемешиванием, **?** — протокол в работе не описан.

| # | Источник | Что прогнозируют | Данные / N | Метод | Метрики | Протокол | Вердикт |
|---|---|---|---|---|---|---|---|
| 1 | Thorrez, *EsportsBench: A Collection of Datasets for Benchmarking Rating Systems in Esports* (preprint, 2024) — [PDF](https://cthorrez.github.io/papers/esportsbench/EsportsBench_preprint.pdf), [код](https://github.com/cthorrez/esports-bench) | Победитель матча в 20 дисциплинах, в том числе CS | CS: 104 737 матчей, 17 806 команд (Liquipedia, все тиры), данные до марта 2024 | Elo, Glicko, Glicko-2, TrueSkill, W&L, mElo, vSKF, GenElo, vElo | CS, тест на последнем году: **Glicko-2 acc 0.6418 / LL 0.6375**; Glicko 0.6417/0.6375; TrueSkill 0.6386/0.6391; Elo 0.6290/0.6473 | WF: online-прогноз до апдейта, гиперпараметры подобраны по LL на train | Высокая доверенность, лучший открытый бенчмарк рейтингов. Минусы: смешаны все тиры, нет карт и рынка |
| 2 | du Plessis, *Esports Betting Technology: ML for Match Prediction and Odds Estimation* (MPhil, UCT, 2024) — [PDF](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download) | Победитель матча CS:GO + генерация коэффициентов | n=11 271 матч, 142 признака (HLTV); тест = весь 2023 год (2 029 матчей) | LR, RF, SVM, kNN, NB, MLP, XGBoost, TrueSkill | Полная выборка: XGB ≈59.3–60.0%, TrueSkill 57.9%. Без Bo1: XGB 61.9%. Только LAN: SVM 62.7% (426 тестовых матчей). Корреляция с де-виг коэффициентами до 0.855. «Все модели прибыльны» на 347 матчах | WF (хронологический 80/20, первые 10% ушли на прогрев) | Протокол честный, точность низкая. Беттинг-бэктест слабый (см. §2) |
| 3 | Švec, *Predicting Counter-Strike Game Outcomes with ML* (BSc, ČVUT, 2022) — [PDF](https://dspace.cvut.cz/server/api/core/bitstreams/7d11f698-b099-4a6a-acd3-2947f72c6aa1/content) | Победитель карты/матча | >40 000 матчей HLTV, все тиры | 6 ML-моделей, GCN, Elo | **Elo 64%** (лучший), RF 63%, GCN около 60% | Кросс-валидация, в коде `shuffle_train=False`; сплит описан нечётко | Средняя доверенность. Главный вывод: Elo не удалось превзойти |
| 4 | Makarov et al., *Predicting Winning Team and Probabilistic Ratings in Dota 2 and CS:GO* (AIST 2017) — [DOI](https://www.doi.org/10.1007/978-3-319-73013-4_17) | Раунд и матч | малая выборка | TrueSkill, деревья, LR | TrueSkill ≈62% на CS:GO (цифра из пересказа в [Bober-Irizar 2024](https://arxiv.org/pdf/2410.02831)) | ? | Низкая: историческая работа, цифру я не проверил |
| 5 | Rejthar & Kotrba, *Confirmation of the validity of the HLTV ranking* (ICGA Journal 45(1), 2023) — [IOS Press](https://content.iospress.com/articles/icga-journal/icg230229) | Объясняющая сила рейтинга HLTV | ? | регрессия по рангам | «Reasonable explanatory power». Разрыв в силе между соседними рангами уменьшается вниз по таблице (пирамида) | ? (полный текст недоступен, 403) | Низкая и средняя; по сути подтверждает, что ранг является информативным признаком |
| 6 | Guan & Tung, *Pre-game paired-comparison modeling of professional League of Legends map outcomes* (arXiv 2609.08060, 2026) — [PDF](https://arxiv.org/pdf/2609.08060) | Победитель карты в LoL | 5 135 карт, 2024–2026; 928 карт сопоставлены с Polymarket | Однослойная логрегрессия: EWMA формы на той же стороне + ridge-shrunk стабильная сила (MAP логистической смешанной модели) + first-pick; соперник REML/BLUP + Platt | Walk-forward Brier **0.2207** против 0.2351 у чисто динамической BT. Против Polymarket на per-game контрактах паритет (Δ=+0.006, CI −0.002…+0.015). С учётом решающих карт рынок впереди на 0.009 Brier (p=0.025); преимущество рынка сосредоточено на Worlds (кросс-регион) | Строгий WF, проверки на утечку, Diebold-Mariano | **Высокая методически** (preprint). Ближайший аналог нашей постановки |
| 7 | Parshakov, *What a Shorter Contest Really Costs…* (arXiv 2610.05251, 2026) — [PDF](https://arxiv.org/pdf/2610.05251) | Дискриминирующая сила формата CS (MR15→MR12) | 72 576 карт, 34 453 матча (HLTV) | Ability slope / residual SD, design effect | Дискриминация первой половины карты упала на 35% в окне вокруг перехода и на 10% по всей панели | наблюдательное исследование | Высокая. Объясняет, почему в CS2 потолок точности ниже |
| 8 | Petri et al., *Bandit Modeling of Map Selection in CS:GO* (arXiv 2106.08888, 2021) — [PDF](https://arxiv.org/pdf/2106.08888) | Выбор и бан карт | >3 500 матчей, >25 000 решений по пикам и банам | Contextual bandits | Команды выбирают субоптимально. Модель даёт до +11% к map win prob | offline policy eval | Средняя. Полезна для симуляции вето |
| 9 | Xenopoulos, Doraiswamy, Silva, *Valuing Player Actions in CS:GO* (arXiv 2011.01324, 2020) — [PDF](https://arxiv.org/pdf/2011.01324) | Победитель раунда по состоянию игры | ≈4 682 демки (по пересказу в UCT) | LR, CatBoost, XGBoost | XGBoost лучший по LL, Brier и AUC, лучше всех откалиброван | split по матчам | Высокая для in-game задачи; к pre-match напрямую не относится |
| 10 | Xenopoulos, Coelho, Silva, *Optimal Team Economic Decisions in Counter-Strike* (arXiv 2109.12990, 2021) — [PDF](https://arxiv.org/pdf/2109.12990) | Game-level WP на старте раунда | train до ноября 2020, тест 12/2020–04/2021 (2 122 демки) | XGBoost, NN | метрики по LL | WF по датам | Высокая, но это in-game |
| 11 | Xenopoulos et al., *ESTA dataset* (arXiv 2209.09861, 2022) — [PDF](https://arxiv.org/pdf/2209.09861) | Датасет и бенчмарк win prediction | 1 558 pro-демок, 8.6 млн действий | — | бенчмарки WP | — | Данные, которыми можно дополнить наши 420 демок |
| 12 | Leathart & Polaczuk, *Temporal Probability Calibration* (arXiv 2002.02644, 2020) — [PDF](https://arxiv.org/pdf/2002.02644) | Калибровка WP по последовательности раундов CS:GO | первый публичный CS:GO-датасет для этой задачи | temperature/Platt, зависящие от длины последовательности | глобальная калибровка недостаточна, нужна условная по номеру раунда | test split | Средняя. Мысль «калибровка зависит от контекста» переносится на наш случай |
| 13 | Dagaev & Stoyan, *Parimutuel betting on the eSports duels: reverse favourite-longshot bias* (J. Economic Psychology 81, 2020) — [WP](https://ideas.repec.org/p/hig/wpaper/216-ec-2019.html), [журнал](https://ideas.repec.org/a/eee/joepsy/v81y2020ics0167487020300660.html) | Эффективность тотализатора CS:GO | специализированный сайт | регрессии FLB | Reverse FLB in- и out-of-sample; ставки на андердогов прибыльны; эффект сильнее у популярных команд | in/out-of-sample | Средняя. Тотализатор, не sharp-рынок |
| 14 | Sweeney, Tuttle & Berg, *Esports Gambling: Market Structure and Biases* (Games and Culture 16(1), 2021) — [обзор](https://blogs.tuni.fi/playlab/game-research-highlights/esports-gambling-rooting-for-the-home-team/) | FLB в денежном и скин-рынке | 2 сайта | регрессии | FLB только у сильных андердогов, особенно у европейских команд против неевропейских; в skins-рынке FLB нет | ? | Средняя |
| 15 | Li, Xiao, Li, Chen, *Re-examining the bias and market inefficiency in eSports betting markets* (JIFS 46(3), 2024) — [IOS](https://content.iospress.com/articles/journal-of-intelligent-and-fuzzy-systems/ifs232932) | FLB/RFLB в LoL, CS:GO, Dota 2, KoG | ? | ? | Знак смещения зависит от игры и турнира | ? (видел только аннотацию) | Низкая и средняя |
| 16 | Walsh & Joshi, *ML for sports betting: should model selection be based on accuracy or calibration?* (MLWA 16, 2024) — [arXiv](https://arxiv.org/pdf/2303.06021), [DOAJ](https://doaj.org/article/2e36e6f3ec6a46b7b54308dee2d11c23) | NBA, выбор модели для ставок | несколько сезонов NBA | отбор по ECE против accuracy | ROI +34.69% (по калибровке) против −35.17% (по accuracy) в среднем | WF по сезонам | Средняя; в 2025 вышла corrigendum. Главная мысль: для денег важна калибровка, а не accuracy |
| 17 | Hubáček, Šourek, Železný, *Exploiting sports-betting market using machine learning* (IJF 35(2), 2019) — [RePEc](https://econpapers.repec.org/RePEc:eee:intfor:v:35:y:2019:i:2:p:783-796); Hubáček & Šír, *Beating the market with a bad predictive model* (arXiv 2010.12508; IJF 2023) — [PDF](https://arxiv.org/pdf/2010.12508) | NBA, ставки | NBA 2007–2014 | CNN + decorrelation loss от рынка + портфельная теория | Прибыль возможна даже при модели хуже рынка, если декоррелировать её от цены | WF | Высокая (IJF) |
| 18 | Egidi, Pauli, Torelli, *Combining historical data and bookmakers' odds in modelling football scores* (Stat. Modelling 18, 2018) — [arXiv](https://arxiv.org/pdf/1802.08848) | Счёт в футболе | 9 сезонов | Bayesian hierarchical Poisson с приором из коэффициентов | Комбинация лучше каждого источника по отдельности | WF | Высокая; шаблон для «рынок как приор» |
| 19 | Arntzen & Hvattum, *Predicting match outcomes in football using team ratings and player ratings* (Stat. Modelling 21(5), 2021) — [abstract](https://statmod.org/smij/Vol21/Iss5/Arntzen/Abstract.html) | Футбол | — | team Elo + plus-minus игроков | Командные и игроковые рейтинги примерно равны; их комбинация **значимо** лучше любого из них | WF | Высокая |
| 20 | Kovalchik, *Searching for the GOAT of tennis win prediction* (JQAS 12(3), 2016) — [VU](https://vuir.vu.edu.au/34652/) | Теннис ATP 2014 | 11 моделей | — | Bookmaker consensus лучший; среди моделей на истории лучший Elo | out-of-sample 2014 | Высокая; важный бенчмарк «рынок против рейтинга» |
| 21 | Shorewala & Yang, *Beyond Winning: Margin of Victory Relative to Expectation* (arXiv 2506.00348, 2025) — [abs](https://arxiv.org/abs/2506.00348) | NBA 2013–2023 | 13 619 игр | MOVDA: апдейт по отклонению фактической маржи от ожидаемой | −1.54% Brier против TrueSkill, +0.58 pp accuracy | ? (видел только аннотацию) | Средняя |
| 22 | Cardozo & Rivero-Wildemauwe, *The Favorite-Longshot Bias in Prediction Markets: Evidence from Polymarket* (arXiv 2609.12878, 2026) — [PDF](https://arxiv.org/pdf/2609.12878) | FLB на Polymarket | 588 млн сделок | доходность по ценовым бакетам | FLB есть в Crypto и Politics, но «surprisingly absent in Sports» | — | Высокая |
| 23 | Moshrefi, *Prices, Probabilities, and Parlays* (arXiv 2607.14430, 2026) — [PDF](https://arxiv.org/pdf/2607.14430) | Калибровка Kalshi в спорте | 23 млн сделок NBA/NHL/MLB | калибровка по бакетам time-to-expiry | Калибровка U-образно зависит от времени до экспирации; хуже всего далеко до старта и у самого конца | — | Высокая для микроструктуры |
| 24 | Le, *Decomposing Crowd Wisdom* (arXiv 2602.19520, 2026) — [PDF](https://arxiv.org/pdf/2602.19520), [код](https://github.com/namanhzz/prediction-market-calibration) | Калибровка Kalshi и Polymarket | 353 млн сделок, 429 тыс. контрактов | иерархическая байесовская рекалибровка | Наклон калибровки зависит от домена, горизонта и размера сделки | OOS 71.5% R² | Средняя и высокая |
| 25 | Goto, Takeishi, Yairi, *Forecast Sports Outcomes under EMH: Odds-Only and GLMs* (arXiv 2604.17194, 2026) — [abs](https://arxiv.org/abs/2604.17194) | Футбол и баскетбол | 90 014 матчей, 5 букмекеров | OO-EPC де-виг; FL-GLM (+1 параметр FLB) | FL-GLM лучше multinomial и logistic GLM для всех букмекеров | ? | Средняя; поддерживает тезис «к рынку стоит добавлять одну поправку, а не 76 признаков» |
| 26 | Hodge et al., *Win Prediction in Multi-Player Esports: Live Professional Match Prediction* (IEEE ToG, 2021) — [PDF](https://eprints.whiterose.ac.uk/152931/1/Win_Prediction_in_Multi_Player_Esports_Live_Professional_Match_Prediction.pdf) | Dota 2, live | 5 744 реплея + 186 pro-матчей | LR, RF, LightGBM | Pre-match **55.8%**, на 20-й минуте 74.6% (по пересказу в UCT) | хронологический 2/3–1/3 | Высокая; pre-match в MOBA тоже около 55–60% |
| 27 | García-Méndez & de Arriba-Pérez, *Explainable e-sports win prediction… in streaming* (arXiv 2510.19671; Entertainment Computing 2025) — [PDF](https://arxiv.org/pdf/2510.19671) | Исход CS:GO | Kaggle «csgo-professional-matches», 383 317 строк по игрокам | streaming ML, sliding windows | Accuracy >90% | nested CV; признаки включают статистику текущего матча | **Завышено**: in-match и пост-матчевые данные |
| 28 | lc-leonardo, *cs2-match-prediction* (GitHub) — [repo](https://github.com/lc-leonardo/cs2-match-prediction) | Победитель карты CS2 | 6 месяцев, >1 000 матчей, топ-50 команд (BO3.gg) | LGBM, RF, XGB, MLP | LGBM 67.2%, Brier 0.231, LL 0.659 | ? (сплит не указан) | Низкая: короткий период, протокол неизвестен |
| 29 | Xu & Moka, *Rating Players of CS:GO Based on Plus/Minus value* (arXiv 2409.05052, 2024) — [PDF](https://arxiv.org/pdf/2409.05052) | Рейтинг игроков | HLTV | ridge/logit/Bayesian plus-minus с приором из Rating 2.0 | plus-minus сильнее связан с разницей очков команды, чем Rating 2.0 | ? | Средняя; шаблон для player-level BT с приором |
| 30 | Björklund et al. (Chalmers BSc, 2018) — [record](https://odr.chalmers.se/items/0d5e1ec1-1dc8-462e-b202-731dc9b994d6/full) | Матчи FACEIT | 6 000 игр, около 1 000 игроков (не pro) | k-means стилей + NN | 65.11% (по пересказу в [Švec](https://dspace.cvut.cz/server/api/core/bitstreams/7d11f698-b099-4a6a-acd3-2947f72c6aa1/content)) | ? | **Нерелевантно для pro**: matchmaking на FACEIT не балансирует стили |

Пропустил как нерелевантные или слабые: Leiden MSc (Schmidt, 2020) — [данные FACEIT, 6 693 матча, сплит 70/30](https://theses.liacs.nl/pdf/2019-2020-SchmidtZachary.pdf); *Skill Issues* (Bober-Irizar et al. 2024) — [симуляция матчмейкинга, а не прогноз pro](https://arxiv.org/pdf/2410.02831); Bednárek et al. 2017 — [предобработка демок](https://www.scitepress.org/Papers/2017/64750/64750.pdf).

---

## 2. Какую точность сообщает литература для pro CS и как она соотносится с нашими 65.8%

**Честные pre-match оценки с хронологическим сплитом и публичными данными лежат в диапазоне 57–64%:**
- Glicko-2 на всех тирах CS (Liquipedia): **64.2%**, LL 0.6375, тест на последнем году ([EsportsBench](https://cthorrez.github.io/papers/esportsbench/EsportsBench_preprint.pdf)). Это сильнейший воспроизводимый бенчмарк. Он смешивает тиры: в данных много матчей с явным фаворитом, но и много шума.
- Elo на >40k матчах HLTV: **64%**, ML-модели не лучше ([Švec 2022](https://dspace.cvut.cz/server/api/core/bitstreams/7d11f698-b099-4a6a-acd3-2947f72c6aa1/content)).
- XGBoost на 142 признаках, тест 2023: около **60%**; без Bo1 61.9%; на LAN 62.7% при n_test=426. Семь признаков дают почти то же, что 142 ([du Plessis 2024](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download)).
- TrueSkill около 57–62% ([du Plessis](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download); Makarov в пересказе [Bober-Irizar](https://arxiv.org/pdf/2410.02831)).

**Наши 65.8% на тирах S/A находятся у верхней границы опубликованного.** Ни одна работа с хронологическим протоколом на pro CS не показывает заметно больше 64–65%. Структурно потолок объясняет [Parshakov 2026](https://arxiv.org/pdf/2610.05251): после перехода на MR12 дискриминирующая сила карты упала на 10–35%, поэтому в CS2 шума больше, чем в CS:GO. Bo1 предсказуем хуже Bo3 ([du Plessis](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download)).

**Сравнение с рынком.** Я не нашёл ни одной рецензируемой работы, где публичная CS-модель сравнивалась бы с sharp closing line (Pinnacle) по accuracy или log-loss. Ближайшие косвенные данные:
- корреляция модельных вероятностей с усреднёнными де-виг коэффициентами 0.74–0.86, MAE около 0.09–0.10 ([du Plessis, табл. 4.9](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download)). Модели заметно расходятся с рынком, а их точность (около 60%) ниже ожидаемой точности рынка;
- в LoL лучшая прозрачная модель в лучшем случае на паритете с Polymarket, а на решающих картах и кросс-региональных матчах рынок значимо лучше ([Guan & Tung 2026](https://arxiv.org/pdf/2609.08060));
- в теннисе bookmaker consensus лучше всех моделей на истории ([Kovalchik 2016](https://vuir.vu.edu.au/34652/)).

Наш вывод «якорь 0.8·рынок + 0.2·VRS не бьётся по accuracy» полностью согласуется с литературой.

**Результаты, которые скорее всего завышены:**
- **>90%** у [García-Méndez 2025](https://arxiv.org/pdf/2510.19671): используется статистика игроков из текущего матча (in-match или пост-матчевые признаки).
- **65.11%** у Chalmers 2018: матчи FACEIT, не pro, и матчмейкинг не балансирует стили ([пересказ в Švec](https://dspace.cvut.cz/server/api/core/bitstreams/7d11f698-b099-4a6a-acd3-2947f72c6aa1/content)).
- **67.2%** у [lc-leonardo](https://github.com/lc-leonardo/cs2-match-prediction): полгода данных, протокол сплита не указан, уровень карт.
- **62.7% на LAN** у du Plessis: тест всего 426 матчей, лучшая модель выбрана постфактум из 8 (multiple comparisons).
- **Прибыльный беттинг у du Plessis**: 347 матчей, средние коэффициенты oddsportal вместо закрытия sharp-книги. Прибыль почти целиком из ставок на андердогов: у kNN 240 ставок на андердогов дали +29.5 единицы. Это совместимо с FLB в мягких книгах ([Sweeney et al.](https://blogs.tuni.fi/playlab/game-research-highlights/esports-gambling-rooting-for-the-home-team/)) и с дисперсией, а не с превосходством модели. Самая прибыльная модель (kNN) хуже всех коррелирует с рынком и до 260-го матча отставала от XGBoost ([du Plessis](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download)).
- **Live-модели** (74–94% в Dota, [Hodge](https://eprints.whiterose.ac.uk/152931/1/Win_Prediction_in_Multi_Player_Esports_Live_Professional_Match_Prediction.pdf)) отвечают на другой вопрос; их pre-match точность 55.8%.

---

## 3. Идеи, которых мы ещё не пробовали, ранжированные по ожидаемой пользе на единицу усилий

Accuracy не меняется при любой монотонной рекалибровке. Поэтому идеи A–B улучшают только log-loss, Brier и ставки. Accuracy могут поднять только идеи, которые **переворачивают фаворита** (C–G), и литература обещает от них в лучшем случае 0.5–1.5 pp.

**A. Рекалибровка якоря одной-двумя поправками (FL-GLM / Platt / temperature, по сегментам).** *Польза высокая, усилия минимальные.*
- Источник: [Goto et al. 2026](https://arxiv.org/abs/2604.17194) — одного параметра FLB поверх рынка хватает, чтобы обойти GLM с признаками; [Walsh & Joshi 2024](https://arxiv.org/pdf/2303.06021) — для решений важна калибровка; [Le 2026](https://arxiv.org/pdf/2602.19520) и [Moshrefi 2026](https://arxiv.org/pdf/2607.14430) — калибровка рынка зависит от домена, времени до старта и размера сделки.
- Ожидаемый эффект: якорь перекалиброван на 12 pp при LL 0.794, так что простой `logit(p') = a + b·logit(p_anchor)` с b<1 скорее всего догонит lgbm-ext (0.620) по LL при той же accuracy. Возможно, это уже сделано; если нет, это обязательный базовый вариант перед любым LGBM.
- Данные: те же, что сейчас.
- Тест: a и b оцениваются walk-forward по событиям, отдельно для Bo1/Bo3, Pinnacle/Polymarket и бакетов времени до старта. Первичная метрика LL, event bootstrap; против lgbm-ext через SPA.

**B. Сегментный анализ, где рынок системно ошибается.** *Польза высокая для ставок, усилия низкие.*
- Источник: в LoL рынок проигрывает модели на внутренних лигах и выигрывает на кросс-региональных матчах и решающих картах ([Guan & Tung](https://arxiv.org/pdf/2609.08060)). FLB у сильных андердогов и смещение «Европа против не-Европы» ([Sweeney et al.](https://blogs.tuni.fi/playlab/game-research-highlights/esports-gambling-rooting-for-the-home-team/)). Reverse FLB у популярных команд ([Dagaev & Stoyan](https://ideas.repec.org/p/hig/wpaper/216-ec-2019.html)). На Polymarket в спорте FLB нет ([Cardozo & Rivero 2026](https://arxiv.org/pdf/2609.12878)).
- Ожидаемый эффект в источниках: отклонения порядка 0.01–0.07 Brier в отдельных сегментах.
- Данные: рыночные цены 2026 + регион, популярность (подписчики или зрители), тир.
- Тест: заранее объявить 3–5 сегментов, считать residual = outcome − p_market с event bootstrap и поправкой Холма. Только потом поправка в модель A.

**C. Glicko-2 / динамическая BT со «стабильной + динамической» силой вместо или рядом с VRS в якоре.** *Польза средняя, усилия низкие.*
- Источник: в CS Glicko-2 лучше Elo на +1.3 pp accuracy и −0.010 LL ([EsportsBench](https://cthorrez.github.io/papers/esportsbench/EsportsBench_preprint.pdf)). В LoL добавление стабильной силы (MAP смешанной модели) к EWMA-форме дало −0.0112 Brier ([Guan & Tung](https://arxiv.org/pdf/2609.08060)). Агрегированные апдейты по rating period, а не по каждому матчу.
- Данные: все 13k матчей PandaScore, включая тиры B/C: граф связности нужен для кросс-регионального переноса силы.
- Тест: заменить VRS в смеси 0.8/0.2 на Glicko-2 (RD, σ и длина периода подбираются по LL на train) и сравнить через SPA. Отдельно проверить кросс-региональные матчи.

**D. Маржа победы с учётом ожидаемой маржи (раунды и карты) в апдейтах рейтинга.** *Польза средняя, усилия низкие.*
- Источник: MOVDA дал −1.5% Brier и +0.58 pp accuracy в NBA ([Shorewala & Yang](https://arxiv.org/abs/2506.00348)). Практики CS тоже учитывают счёт карты ([esports-forecasts](https://medium.com/esports-forecasts/improved-counterstrike-rating-system-4a3157ab1f1)). Предостережение: в LoL расширение апдейта сверх бинарного исхода ухудшало результат ([Guan & Tung](https://arxiv.org/pdf/2609.08060)).
- Данные: счёт раундов по картам (HLTV уже есть).
- Тест: Glicko или Elo с апдейтом по (раунды − ожидаемые раунды) при tanh-насыщении. Против варианта C с бинарным исходом, LL.

**E. Обработка смены состава через неопределённость, а не через player-рейтинги напрямую.** *Польза средняя, усилия средние.*
- Источник: комбинация командного и игрокового рейтингов значимо лучше каждого по отдельности ([Arntzen & Hvattum 2021](https://statmod.org/smij/Vol21/Iss5/Arntzen/Abstract.html)). Player-average Elo лучше переносит ростерные изменения в Dota 2 ([d2mcs](https://d2mcs.github.io/model-info/elo.html)). Bayesian plus-minus с приором из Rating 2.0 ([Xu & Moka](https://arxiv.org/pdf/2409.05052)). Наш OpenSkill дал крошечный эффект, но, судя по описанию, использовался как отдельный рейтинг, а не как механизм для смены состава.
- Ожидаемый эффект: сосредоточен на 5–15% матчей после трансферов, поэтому на всей выборке он маленький.
- Данные: составы HLTV по датам.
- Тест: при смене k из 5 игроков увеличивать RD (Glicko) пропорционально k и сдвигать рейтинг к взвешенной смеси «команда + plus-minus новичков». Pre-declared подвыборка «≤N карт после смены состава».

**F. Модель уровня карт + симуляция вето + поправка на серийную корреляцию.** *Польза средняя и низкая, усилия высокие.*
- Источник: вето предсказуемо по контексту, и команды выбирают субоптимально ([Petri et al. 2021](https://arxiv.org/pdf/2106.08888)). Карты внутри серии не независимы, design effect оценивается по обычным результатам ([Parshakov 2026](https://arxiv.org/pdf/2610.05251)). Решающие карты — главное место, где рынок сильнее модели ([Guan & Tung](https://arxiv.org/pdf/2609.08060)). Наш вариант «Bo3 veto with shrinkage» провалился; отличия здесь: иерархическая team×map модель (частичный пулинг к командной силе), вероятностное вето (bandit или мультиномиальная логрегрессия по истории пиков), серия считается с корреляцией карт, а не биномиально.
- Количественного эффекта для CS в литературе нет. Честно: ожидать +0–1 pp на Bo3.
- Данные: вето и карты HLTV.
- Тест: сравнивать только на Bo3/Bo5, LL серии; отдельно LL карты на известном пике (верхняя граница пользы).

**G. Экономная модель вместо lgbm-ext на 76 признаках.** *Польза низкая и средняя, усилия низкие.*
- Источник: 7 признаков ≈ 142 ([du Plessis](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download)). Больше признаков означало монотонно хуже ([Guan & Tung](https://arxiv.org/pdf/2609.08060)).
- Тест: L1-логрегрессия на logit(якоря) + 3–8 признаков (Glicko diff, RD, roster-change, форма на той же карте) против lgbm-ext по LL. Меньше дисперсия означает более узкие bootstrap-интервалы.

**H. Микроструктура рынка: движение линии, время до старта, расхождение площадок.** *Польза неизвестна (потенциально единственный источник прироста accuracy), усилия средние.*
- Источник: калибровка зависит от time-to-expiry ([Moshrefi](https://arxiv.org/pdf/2607.14430)) и размера сделок ([Le](https://arxiv.org/pdf/2602.19520)). Закрытие точнее открытия (общая литература, см. [Kalshi/VoxEU](https://cepr.org/index%2Ephp/voxeu/columns/economics-kalshi-prediction-market)).
- Данные: временные ряды цен Pinnacle, Polymarket и Kalshi (не только снимки), объём.
- Тест: признаки «Δlogit open→close», «Pinnacle − Polymarket» поверх якоря. Строго следить, чтобы цена бралась на фиксированный горизонт до старта.

**I. Декорреляция от рынка (Hubáček).** *Только для ставок, усилия средние.*
- Источник: модель хуже рынка может быть прибыльной при функции потерь, штрафующей корреляцию с ценой ([Hubáček et al. 2019](https://econpapers.repec.org/RePEc:eee:intfor:v:35:y:2019:i:2:p:783-796); [Hubáček & Šír](https://arxiv.org/pdf/2010.12508)).
- Тест: метрика CLV/ROI против Pinnacle close на 2026, а не accuracy.

**J. Рынок как приор в байесовской модели силы.** *Польза низкая, усилия средние.*
- Источник: [Egidi et al. 2018](https://arxiv.org/pdf/1802.08848).
- Применение: market-implied рейтинги на 2026 используются как наблюдения в рейтинговой модели. Это даёт силу команд для матчей без котировок, например тир B, Bo1-квалификации.

---

## 4. Вывод

- **Доказательств, что модели на публичных данных обыгрывают closing-линии sharp-рынка в CS, в литературе нет.** Единственная CS-работа с «прибыльным» бэктестом ([du Plessis 2024](https://open.uct.ac.za/bitstreams/a00dd7ab-fe92-45e8-b7d1-f8705b3e92bd/download)) использует средние коэффициенты на 347 матчах. Её прибыль — ставки на андердогов, и она согласуется с FLB в мягких книгах, а не с превосходством модели.
- В смежных дисциплинах лучшая прозрачная модель в лучшем случае на паритете с рынком: LoL против Polymarket ([Guan & Tung 2026](https://arxiv.org/pdf/2609.08060)), теннис ([Kovalchik 2016](https://vuir.vu.edu.au/34652/)).
- Наш потолок около 65.8% и неудача 117 конфигураций против якоря (SPA p=0.82) соответствуют лучшему опубликованному уровню: Glicko-2 64.2% ([EsportsBench](https://cthorrez.github.io/papers/esportsbench/EsportsBench_preprint.pdf)). MR12 структурно снизил предсказуемость CS2 ([Parshakov 2026](https://arxiv.org/pdf/2610.05251)).

Где может оставаться выигрыш:
1. **Калибровка, а не accuracy.** Якорь перекалиброван, а рекалибровка рынка одним-двумя параметрами по сегментам — самый дешёвый и подкреплённый литературой выигрыш по LL и Brier.
2. **Сегменты, где рынок исторически смещён.** Сильные андердоги, популярные команды, кросс-региональные матчи, решающие карты.
3. **Расхождения между площадками и динамика по времени**, а не сам исход матча.
4. **Улучшения второго порядка в рейтинговой части** (Glicko-2, маржа победы, смена состава через RD). Они могут дать доли процентного пункта accuracy и заметный прирост на подвыборках, но не позволяют ожидать, что якорь будет побит по accuracy.
