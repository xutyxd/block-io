# El servicio de Block IO

El motor, con una puerta HTTP. Lo usará la API S3, pero también puedes hablar con él directamente.
Si aún no sabes qué es un trozo o un contenedor, empieza por la [guía](guia.md).

**Contenido:**
[Arrancarlo](#-arrancarlo) ·
[Rutas](#-rutas) ·
[Cuánto hay y cuánto ocupa](#-cuánto-hay-y-cuánto-ocupa) ·
[Métricas](#-métricas) ·
[Tareas](#-lo-que-hace-solo) ·
[Configuración](#-configuración) ·
[Kubernetes](#-en-kubernetes) ·
[Problemas](#-si-algo-va-mal) ·
[El código](#-mapa-del-código)

## 🚀 Arrancarlo

Con Docker:

```bash
docker build -t block-io .
```

```bash
docker run -d --name block-io --stop-timeout 30 -p 127.0.0.1:8080:8080 -p 127.0.0.1:9090:9090 -v block-io:/data block-io
```

La imagen pesa 5 MB porque solo lleva el programa. No tiene consola: para saber qué pasa están los logs, `/stats` y `/metrics`.
Cómo está hecha y cómo sale cada versión: [publicar.md](publicar.md).

O desde el código, con los datos en la carpeta `data`:

```bash
LOG_FORMAT=text cargo run --release -p block-io-server
```

Prueba a guardar algo y a leerlo:

```bash
curl --data-binary @foto.jpg -H 'X-Blob-Metadata: foto.jpg' localhost:8080/blobs
```

```json
{"id":"e8562c53f00774183b05df89d4c62356","size":18982,"createdAt":"2026-12-25T01:52:03.000Z","metadata":"foto.jpg"}
```

```bash
curl -o copia.jpg localhost:8080/blobs/e8562c53f00774183b05df89d4c62356
```

> [!WARNING]
> No tiene usuarios ni cifra la conexión: quien llega al puerto puede leer y borrar todo. No lo abras a internet.
> `ACCESS_TOKEN` pide una clave, pero es una segunda barrera, no la única.

## 🧭 Rutas

| Ruta | Qué hace |
|---|---|
| `POST /blobs` | Sube un fichero. El cuerpo es el fichero, tal cual |
| `GET /blobs/{id}` | Lo descarga entero, o solo una parte con la cabecera `Range` |
| `HEAD /blobs/{id}` | Tamaño, fecha y datos extra, sin el contenido |
| `DELETE /blobs/{id}` | Lo borra |
| `GET /blobs?limit=&after=` | Lista los ids por páginas. El siguiente `after` es `nextPageToken` |
| `POST /blobs/join` | Une varios en uno, sin copiar los datos: `{"parts":["id1","id2"]}` |
| `GET /stats` | Cuántos ficheros hay, cuánto pesan y cuánto ocupan |
| `GET` y `POST /maintenance` | Cómo fue la última limpieza, o empezar una ahora |
| `GET` y `POST /maintenance/verification` | Lo mismo, con la comprobación de daños |
| `GET /health-check` | Si funciona. No necesita la clave |

**Al subir** se puede elegir:

- `X-Blob-Metadata`: hasta 16 KiB de texto tuyo. Vuelve igual en cada descarga. Solo letras ASCII, así que un nombre con tildes hay que codificarlo.
- `?max_chain=0` a `32`: cuántas [diferencias](guia.md#-diferencias-entre-trozos-parecidos) se pueden encadenar. Por defecto, 1.
- `?deduplication=file`: solo ahorra con ficheros idénticos. Da menos trabajo, y sirve para lo que sabes que no se repite.

**Cuando responde 201, el fichero ya está a salvo** de un corte de luz. Si la subida se corta antes, es como si nunca hubiera empezado.

**Si una descarga falla a la mitad**, la conexión se cierra antes de tiempo. Nunca parece completa: el tamaño no coincide con `Content-Length`.

Los errores tienen la misma forma que en Bia:

```json
{"message":"Not found","code":"NOT_FOUND","reason":"Blob 0000… not found"}
```

| Código | `code` | Qué ha pasado |
|---|---|---|
| 400 | `BAD_REQUEST` | Algo de la petición está mal. `reason` dice qué |
| 401 | `UNAUTHORIZED` | Falta la clave, o no es esa |
| 404 | `NOT_FOUND` | Ese fichero o esa ruta no existen |
| 416 | `INVALID_RANGE` | La parte pedida empieza después del final |
| 500 | `DAMAGED` | El disco ha perdido o cambiado un trozo de ese fichero |
| 503 | `TOO_MANY_TRANSFERS` | Demasiadas a la vez. Reintentar en un segundo |
| 503 | `READ_ONLY` | Falló una escritura. Hay que reiniciar el servicio |
| 507 | `NO_SPACE` | No queda sitio |

## 📊 Cuánto hay y cuánto ocupa

```bash
curl localhost:8080/stats
```

| Campo | Qué es |
|---|---|
| `blobs` | Cuántos ficheros hay |
| `blobsSize` | Cuánto **pesan**, sumados |
| `storedSize` | Cuánto **ocupan de verdad**, tras quitar lo repetido y comprimir |
| `savedPercent` | Cuánto se ahorra. Con ficheros diminutos puede ser negativo |
| `diskSize` | Todo lo que ocupan los contenedores en el disco |
| `garbageSize` | La parte de lo borrado que aún no se ha limpiado |
| `retiredSize` | Lo ya limpiado, que espera 24 horas por si una copia de seguridad lo está leyendo |
| `reservedSize` | Lo apartado para lo próximo que llegue |
| `indexSize` | El índice, que va aparte |
| `volumeFreeSize` | Lo que queda libre en el disco |
| `sinceStart` | Qué ha pasado desde que arrancó: recibido, escrito y trozos repetidos |

`diskSize` es siempre la suma de `storedSize`, `garbageSize`, `retiredSize` y `reservedSize`.
Recién instalado ya marca 1 GiB: es el primer contenedor, que se aparta entero para que escribir en él no pueda fallar por falta de sitio.

## 📈 Métricas

Lo mismo y bastante más, en formato Prometheus, que también lee VictoriaMetrics:

```bash
curl localhost:9090/metrics
```

Están **en otro puerto** a propósito. Así tu sistema de métricas puede entrar ahí sin poder tocar los ficheros.

| Pregunta | Métrica |
|---|---|
| ¿Cuántos ficheros hay? | `blockio_blobs` |
| ¿Cuánto pesan? | `blockio_blobs_bytes` |
| ¿Cuánto ocupan de verdad? | `blockio_stored_bytes` |
| ¿En qué se va el disco? | `blockio_disk_bytes`, por `state`: `stored`, `garbage`, `retired`, `reserved` |
| ¿Cuánto queda? | `blockio_volume_free_bytes`, `blockio_max_bytes`, `blockio_index_bytes` |
| ¿Cuánto se repite lo que sube? | `blockio_uploaded_chunks_total`, por `result`: `repeated`, `difference`, `complete` |
| ¿Cuánto se escribe de lo que llega? | `blockio_written_bytes_total` entre `blockio_uploaded_bytes_total` |
| ¿Va lento el disco? | `blockio_disk_sync_seconds_sum` entre `blockio_disk_sync_seconds_count` |
| ¿Cuántas peticiones, y cómo acaban? | `blockio_http_requests_total`, por `method`, `route` y `status` |
| ¿Cuánto tardan? | `blockio_http_request_duration_seconds` |
| ¿Cuánto entra y sale? | `blockio_http_received_bytes_total`, `blockio_http_sent_bytes_total` |
| ¿Se cortan las transferencias? | `blockio_http_interrupted_transfers_total`, por `kind`: `upload`, `download` |
| ¿Hay algo dañado? | `blockio_damaged_blobs`, `blockio_damaged_chunks`, `blockio_damaged_reads_total` |
| ¿Limpia y comprueba cuando toca? | `blockio_task_last_end_timestamp_seconds`, `blockio_task_failures_total`, por `task` |
| ¿Cuánta memoria y procesador usa? | `process_resident_memory_bytes`, `process_cpu_seconds_total` |

### Para tus gráficas

| Gráfica | Consulta |
|---|---|
| Ahorro, en % | `100 * (1 - blockio_stored_bytes / blockio_blobs_bytes)` |
| Subida, en bytes por segundo | `rate(blockio_http_received_bytes_total[5m])` |
| Trozos repetidos, en % | `100 * sum(rate(blockio_uploaded_chunks_total{result="repeated"}[1h])) / sum(rate(blockio_uploaded_chunks_total[1h]))` |
| Lo que tarda el disco en confirmar | `rate(blockio_disk_sync_seconds_sum[5m]) / rate(blockio_disk_sync_seconds_count[5m])` |

### Para tus alertas

| Alerta | Consulta | Por qué |
|---|---|---|
| Ficheros dañados | `blockio_damaged_blobs > 0` | Hay que volver a subirlos o restaurar la copia |
| Solo lectura | `blockio_read_only == 1` | Falló una escritura: el disco puede estar muriendo |
| Queda poco sitio | `blockio_volume_free_bytes < 20e9` | Deja de aceptar subidas cuando quedan menos de 4 contenedores |
| No comprueba | `time() - blockio_task_last_end_timestamp_seconds{task="verification"} > 9 * 86400` | Un daño pasaría desapercibido |
| Falla una tarea | `increase(blockio_task_failures_total[1d]) > 0` | El motivo está en los logs |

## 🔁 Lo que hace solo

- **Limpiar**, al arrancar y cada hora: recupera el sitio de lo borrado. Lo que limpia tarda 24 horas en volver al disco.
- **Comprobar**, cada 7 días: lee todo el disco y busca daños. Recuerda el último resultado aunque se reinicie.

Mientras comprueba se puede subir y bajar, pero la limpieza espera a que termine.

## 🔧 Configuración

Todo son variables de entorno, y todas son opcionales. Están explicadas en [`.env.example`](../.env.example). Las que más importan:

| Variable | Por defecto | Para qué |
|---|---|---|
| `MAX_SIZE` | sin límite | Lo máximo que pueden ocupar los contenedores: `500GiB`. El índice va aparte |
| `MAX_TRANSFERS` | 64 | Subidas y descargas a la vez. Cada una usa unos 10 MiB de memoria |
| `ACCESS_TOKEN` | sin clave | Lo que hay que mandar como `Authorization: Bearer …` |
| `RETIRED_TIME` | `24h` | Tiene que ser más de lo que tarde tu copia de seguridad |

Un valor que no se entiende impide arrancar, y dice cuál es. Mejor eso que ignorarlo sin avisar.

## ☸ En Kubernetes

- **Una sola copia**, con `StatefulSet`. Si arrancan dos sobre los mismos datos, la segunda se niega.
- **Puertos:** llama `metrics` al 9090, y abre solo ese a tu recolector.
- **Permisos:** corre como usuario 1000, sin privilegios. El volumen necesita `fsGroup: 1000`, o ser suyo. Solo escribe en `/data`, así que admite `readOnlyRootFilesystem: true`.
- **Memoria:** con 64 transferencias a la vez llegó a 660 MiB. Con un límite de 1 GiB va sobrado.
- **`/health-check`** para `livenessProbe` y `startupProbe`. Da un `startupProbe` generoso: tras un corte de luz puede tardar en abrir.
- **`terminationGracePeriodSeconds: 30`** o más: al parar espera hasta 20 segundos a que terminen las transferencias.

Los manifiestos llegarán con la fase 5.

## 🩹 Si algo va mal

| Lo que ves | Qué hacer |
|---|---|
| `507` al subir | Borrar y `POST /maintenance`. El sitio vuelve pasadas 24 horas (`RETIRED_TIME`) |
| `503 READ_ONLY` y `/health-check` en 503 | Reiniciar. Kubernetes lo hace solo. Si se repite, mirar el disco |
| `500 DAMAGED` | `GET /maintenance/verification` da la lista. Volver a subir el mismo contenido lo repara |
| No arranca | El motivo está en la última línea de los logs |
| Se cortó de golpe | Nada. Al arrancar recupera todo lo que confirmó |

Los logs son una línea JSON por suceso, con los mismos nombres que en Bia. `request_id` une los de una petición: es la cabecera `X-Request-Id`, y si mandas la tuya la respeta.

## 🧭 Mapa del código

Está organizado como Bia, así que casi todo te sonará:

| Aquí | En Bia |
|---|---|
| [`server/src/app.rs`](../server/src/app.rs) | `server.ts`: crea cada servicio, los controladores y el servidor |
| [`server/src/blob/`](../server/src/blob) | Un módulo, con su controlador y su servicio |
| [`server/src/stats/`](../server/src/stats) | Los números de `/stats` |
| [`server/src/maintenance/`](../server/src/maintenance) | La limpieza y la comprobación |
| [`server/src/crosscutting/common/`](../server/src/crosscutting/common) | `EnvironmentService`, `LoggerService`, `RequestId` |
| [`server/src/crosscutting/http_server/`](../server/src/crosscutting/http_server) | `HTTPServer`, `HTTPController`, `HTTPResponse` |
| [`server/src/crosscutting/engine/`](../server/src/crosscutting/engine) | `OryErrorService`: traduce los errores a respuestas |
| [`server/src/crosscutting/metrics/`](../server/src/crosscutting/metrics) | Nuevo: las métricas |

Empieza por [`blob_controller.rs`](../server/src/blob/blob_controller.rs).
