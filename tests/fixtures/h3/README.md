# Semana ISO y WAL de QuestDB 10.1.0

En una base de datos vacía de la revisión indicada en `oracle.json`, ejecutar las sentencias de ese archivo por orden con `/exec`. Esperar a que `writerTxn` alcance `sequencerTxn` antes de las últimas dos consultas. Parar el servidor y copiar sin recortar `db/week_probe/{_meta,_txn,2020-W53,2021-W01}`. Los identificadores internos de tabla pueden variar.

El test de lectura usa esos archivos de la tabla BYPASS WAL. Las otras dos tablas aportan resultados SQL para comprobar orden y deduplicación, sin importar sus ficheros WAL.
