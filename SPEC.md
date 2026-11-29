# SPEC.md

- R1 provider: OAuth-токен GigaChat и SSE-стрим текста по кускам
- R2 agent: цикл вызов тула -> результат -> продолжение
- R3 agent: битый JSON в аргументах тула -> ретрай с текстом ошибки, максимум 3, не паника
- R4 tools: путь вне workspace или симлинк наружу -> отказ
- R5 agent: лимит 40 шагов -> чистый выход, не зависание
- R6 tools: read, write, list, bash
- R7 tui: три зоны (лог / ввод / статус), Rounded-рамки, цвета из theme, Ctrl-C восстанавливает терминал
- R8 main: headless-режим, JSON в stdout, коды возврата 0 / 1 / 3