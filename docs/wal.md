# Plan de WAL para H3

El objetivo es poder confirmar lotes de ingestión y reconstruir las particiones en segundo plano, incluso tras matar el proceso. La unidad de orden es la tabla. El formato del registro es privado de este port. La referencia de comportamiento es QuestDB 10.1.0, revisión `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Secuencia de implementación y criterios de aceptación

1. Cerrado el 2026-12-14. `tests/fixtures/h3` conserva una tabla BYPASS WAL del original para el cruce 2020-W53/2021-W01 y sus resultados.
2. Implementado en el primer corte. La creación explícita WAL y el secuenciador por tabla guardan cada lote tipado como evento inmutable. Validan todas las filas antes de publicarlo y sincronizan el evento antes de publicar atómicamente el número confirmado.
3. Implementado en el primer corte. Lectores y aplicación comparten los eventos confirmados, ordenan por timestamp y conservan el orden de llegada en empates sin DEDUP. DEDUP conserva la última fila por clave y la posición de una clave existente. Para lotes con claves adicionales INT, LONG, STRING y VARCHAR, las claves nuevas se ordenan dentro del mismo timestamp. El cotejo incluye claves compuestas con tres columnas, NULL, vacío y Unicode. Los comparadores de texto usan longitud y bytes de almacenamiento (UTF-16 LE para STRING, UTF-8 para VARCHAR). El checkpoint y la purga se prueban frente a interrupciones.
4. Integrado parcialmente. CREATE, CTAS, INSERT, transacciones PostgreSQL e ILP están conectados. Hay merge de lotes concurrentes compatibles, recuperación al arrancar, aplicación en segundo plano, vaciado manual e inspección de la cola.
5. Parcialmente verificado con QuestDB 10.1.0 y pruebas de concurrencia, corrupción, rollback, reinicio, SIGKILL en 20 puntos y suite completa. Siguen pendientes más cotejos de empates y deduplicación compuesta.

## Contrato de referencia

En `core/src/main/java/io/questdb/cairo`, `wal/WalWriter.commit0` y `wal/seq/TableSequencerImpl` ordenan los datos antes de asignar la transacción global de la tabla. `wal/ApplyWal2TableJob` retoma la aplicación desde la secuencia del escritor. `TableUtils.calculateTxnLagChecksum` incluye la secuencia en el checksum. `wal/WalPurgeJob` separa la purga de la confirmación. Los casos de referencia incluyen `DedupWalWriterTest`, `WalApplyDrainTest`, `WalTableFailureTest` y `WalPurgeJobTest`.

El port conserva la lectura inmediata de sus escrituras confirmadas combinando los eventos pendientes en memoria. El servidor de referencia puede tardar en mostrar esas filas. Los clientes que reenvíen una operación tras perder la respuesta pueden duplicar datos salvo que usen claves DEDUP. Se presupone un sistema de archivos local que respeta fsync de ficheros y directorios y rename atómico.

## Pendiente

El checkpoint indexa los segmentos pendientes por partición, lee y reconstruye una sola partición cada vez y escribe únicamente las afectadas, en directorios con sufijo de secuencia. Conserva los directorios registrados por el _txn anterior hasta sincronizar el nuevo checkpoint. El mapa de deduplicación retiene las claves de un solo timestamp a la vez. La memoria de datos durante la aplicación depende de la mayor partición afectada con sus eventos y del mayor segmento, además del índice de segmentos por partición y los metadatos. Un segmento que abarca varias particiones se decodifica de nuevo para cada una de ellas. Faltan un presupuesto de memoria explícito, procesamiento parcial de segmentos y de particiones grandes, purga acotada, cotejo de claves de otros tipos y grupos de transacciones aplicadas juntos, y más tipos y controles DDL. Las consultas aún materializan toda la tabla. El formato WAL QuestDB no se lee ni se escribe.
