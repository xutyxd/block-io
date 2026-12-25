# Block IO: diseño de la v1

> ¿Primera vez aquí? Empieza por la [guía](guia.md): cuenta lo mismo con dibujos y sin tanto detalle.

Estado: **fases 1 y 2 hechas** (2026-12-25): el motor existe como librería (sección 9) y como servicio HTTP (sección 10).
Este repositorio es **solo el motor** y su servicio. La API irá en otro.

## 1. Qué es

Almacenamiento de ficheros compatible con S3, autoalojado y gratuito (MIT), que corre en Kubernetes.
Trocea, deduplica y comprime lo que recibe, guarda solo las diferencias entre trozos parecidos, y lo guarda de forma que un corte de luz no corrompa nada.

Prioridades, en orden:

1. Seguridad del dato.
2. Ahorro de espacio.
3. Velocidad, con un suelo de 20-50 MB/s por subida si la red lo permite.

### Fuera de la v1

- Usuarios, grupos, permisos y cuotas por usuario: los pondrá otra API por encima, con Ory.
- Versionado, papelera, caducidad automática y consola web.
- Réplicas, erasure coding y varios nodos de almacenamiento.
- Cifrado en reposo hecho por el motor.
- Imagen ARM. No se usará nada que la impida.

## 2. Piezas

```
 rclone / SDK de AWS / tu futura API con Ory
                    │  S3 (HTTP, SigV4)
                    ▼
        ┌───────────────────────┐        ┌────────────┐
        │  API S3 (TypeScript)  │───────▶│ PostgreSQL │  bucket + clave → blob
        │  sin estado, N copias │        └────────────┘
        └───────────┬───────────┘
                    │  HTTP interno, en streaming
                    ▼
        ┌───────────────────────┐        ┌────────────┐
        │     Motor (Rust)      │───────▶│ Disco local│  contenedores + índice
        │     una sola copia    │        └────────────┘
        └───────────────────────┘
```

**Regla principal:** la API no sabe qué es un chunk y el motor no sabe qué es un bucket.
El motor recibe bytes y devuelve un identificador de *blob*. PostgreSQL solo guarda qué blob hay detrás de cada nombre.

Cambio respecto a los proyectos anteriores: las referencias a chunks ya no viven en la base de datos.
Las lleva el motor, que es el único que toca el disco, y así no pueden descuadrarse.

## 3. Motor

### 3.1 Contenedores

- Ficheros de 1 GiB en los que solo se añade al final. Se reservan con `fallocate` al crearlos.
- Cada registro lleva: versión de formato, tipo, clave (hash o id), tamaño original, tamaño guardado, marca de compresión, hueco para cifrado, trozo base y huellas de parecido (3.5) y dos sumas de control: una de la cabecera y otra del contenido.
- Tipos de registro: chunk, manifiesto, borrado, relevo (este contenedor sustituye a otro) y sello (contenedor completo).
- La suma de la cabecera incluye un número secreto del contenedor y la posición. Así, un fichero subido por un usuario no puede colar registros falsos.
- El formato exacto está documentado en `src/container/record.rs`, `src/container/container.rs` y `src/blob/manifest.rs`.
- Los chunks van seguidos, sin redondear a 4 KiB. Un disco con millones de chunks tendrá miles de ficheros, no millones.

### 3.2 Escritura

1. Se corta el flujo en chunks con FastCDC (sucesor más rápido de Rabin). Tamaño medio 128 KiB, mínimo 32 KiB, máximo 512 KiB (decidido midiendo, sección 8). Es configurable, pero cambiarlo impide compartir con lo ya guardado.
2. Se calcula blake3 del contenido **original**.
3. Si el chunk existe, solo se apunta la referencia.
4. Si no existe, se prueba a comprimir y, si hay uno parecido, a guardar solo la diferencia (3.5). Comprimir tiene que ahorrar al menos un 2 %; si no, va en crudo.
5. Al terminar se hace `fsync` de los chunks, se escribe el manifiesto y se hace otro `fsync`. **Solo entonces** se responde que la subida está hecha.

Son dos `fsync` y no uno para que nunca pueda haber un manifiesto en disco al que le falten chunks.
Si una escritura falla, el motor pasa a solo lectura hasta que se vuelve a abrir.

Varias subidas simultáneas comparten el mismo `fsync`.
Una subida cortada nunca llega a tener manifiesto, así que no existe para nadie y su espacio se recupera después.

### 3.3 Compresión

zstd nivel 3. Medido sobre trozos de 256 KiB, un hilo, en tu equipo:

| Nivel | Texto: ocupa | Texto: velocidad | Vídeo: ocupa | Vídeo: velocidad |
|---|---|---|---|---|
| 3 | 21,4 % | 171 MiB/s | 99,5 % | 459 MiB/s |
| 6 | 19,9 % | 72 MiB/s | 99,5 % | 430 MiB/s |
| 9 | 19,5 % | 44 MiB/s | 99,5 % | 325 MiB/s |
| 12 | 19,2 % | 9 MiB/s | 99,5 % | 105 MiB/s |

Subir de nivel cuesta mucha velocidad y ahorra muy poco. Es el punto medio entre espacio y velocidad.
La muestra es pequeña (JSON, HTML y un vídeo); se repetirá con ficheros reales.

### 3.4 Deduplicación

- Global: el mismo chunk en dos buckets se guarda una vez.
- Dos modos por subida (la API los elige según el bucket): `chunks` (por defecto) y `file` (solo ficheros iguales).
- Los modos casi nunca comparten datos entre sí, porque cortan distinto.
- El modo `off` previsto se ha quitado: el índice va por hash, así que apagarlo no ahorraba nada y complicaba el motor.

### 3.5 Diferencias entre trozos parecidos

Deduplicar solo aprovecha trozos idénticos. Si cambia un byte, el trozo entero es nuevo.
Con esto, un trozo que se parece a otro ya guardado (su *base*) se guarda como la diferencia con él.

- **Cómo se encuentran:** cada trozo tiene dos huellas de 32 bits que casi no cambian con cambios pequeños. El índice recuerda el último trozo con cada huella. Son solo pistas: si se pierden, se ahorra menos, pero no se pierde nada.
- **Cuándo se usa:** solo si la diferencia ocupa al menos un 25 % menos que el trozo completo.
- **Cadenas:** la base puede ser a su vez una diferencia. `max_chain` dice cuántos trozos más pueden hacer falta para leer uno, y **se elige en cada subida** (la API lo hará por bucket):

| `max_chain` | Para qué |
|---|---|
| 0 | Sin diferencias: cada trozo se lee solo |
| 1 (por defecto) | La base siempre está completa |
| 2 a 32 | Datos de poco riesgo: algo menos de espacio, lectura más lenta y más ficheros afectados por un daño |

Reglas que lo hacen seguro:

- Mientras se use una diferencia, su base cuenta como usada: borrar el fichero original no la elimina.
- Una subida nunca reutiliza un trozo que necesite más cadena de la que ella permite: lo guarda de nuevo, completo.
- Un trozo que ya se conocía solo se sustituye por uno **completo**. Así una cadena en uso solo puede acortarse, y nunca hay ciclos.

Medido con el motor, comparando byte a byte lo recuperado:

| Datos | Original | Sin diferencias | `max_chain` 1 | `max_chain` 32 |
|---|---|---|---|---|
| 12 copias mensuales de `moddable`, en `.tar` | 1.737 MiB | 568 MiB | 120 MiB | 118 MiB |
| `diskio-core`, `diskio-server` y `file-portals-web`, una copia por commit | 720 MiB | 44 MiB | 20 MiB | 19 MiB |
| Música, 1 GiB | 1.024 MiB | 973 MiB | 968 MiB | - |
| Fotos de WhatsApp | 410 MiB | 395 MiB | 395 MiB | - |

Las copias son versiones reales sacadas del historial de git, no copias de seguridad hechas en su día.
**Las cadenas largas ahorran muy poco más** en estas pruebas; por eso el valor por defecto es 1.
La cifra sin diferencias de `moddable` depende mucho de qué commit se tome cada mes: entre 514 y 654 MiB. Con diferencias se queda siempre cerca de 118.

### 3.6 Lectura

- Un rango se localiza con los tamaños del manifiesto, sin leer los chunks anteriores.
- Se lee un chunk cada vez, sin adelantar. La memoria solo crece con la lista de chunks (36 bytes por chunk).
- Una descarga empezada termina bien aunque el fichero se borre a la vez.
- Una diferencia obliga a leer también su base, y toda su cadena si la tiene.
- Cada chunk se comprueba con su hash antes de entregarlo. Si está corrupto, la descarga falla; nunca se entregan datos malos en silencio.

### 3.7 Borrado y recuperación de espacio

- Borrar escribe un registro de borrado y resta referencias. El disco no se libera al momento.
- `maintain()` reescribe los contenedores ya llenos con un 30 % o más de datos muertos y elimina los viejos. El servicio lo lanza al arrancar y cada hora.
- Esa limpieza necesita sitio: el motor reserva siempre dos contenedores libres para ella.

### 3.8 Índice y arranque

- Índice embebido hash → contenedor, posición, tamaño y referencias. Es `redb`, con los cambios recientes en memoria.
- **El índice es prescindible:** se puede reconstruir leyendo los contenedores.
- Solo se guarda después de sincronizar los contenedores, para que nunca sepa más que ellos.
- Al arrancar se lee lo que el índice no conocía, normalmente el final del último contenedor, y se descarta lo que quedó a medias.
- Con 2 TB saldrían unos 13 millones de chunks. Medido con 9.500-16.000 chunks, el índice ocupa entre 120 y 270 bytes por chunk: serían 1,5-3,5 GB. Se revisa entero en cada arranque; con ese tamaño **no se ha medido** cuánto tarda.
- Esa medida es de antes de las diferencias (3.5). Sus huellas lo agrandan: en una prueba pequeña con música, un 75 % (de 0,6 a 1,1 MiB). Con 2 TB habría que contar con 2,5-6 GB.

### 3.9 Espacio

- El motor respeta un tamaño máximo configurado (`MAX_SIZE`) y responde "sin espacio" antes de llenar el disco.
- Con o sin ese máximo, mira lo que queda libre y siempre deja un contenedor de margen. Sin él, el índice no podría crecer y el motor se quedaría en solo lectura.
- Ese máximo cuenta los contenedores, no el índice. Hay que dejar sitio aparte.
- Lo compactado no libera disco hasta pasadas las 24 h de espera. Con el disco lleno, ese plazo también cuenta.
- Hace falta porque el almacenamiento por defecto de k3s (`local-path`) ignora el límite de capacidad que se le pide.
- Lo recomendado es un volumen LVM dedicado, como los que ya usas (`/srv/database`). LVM garantiza que nadie más use el espacio, y sustituye al antiguo `diskio.dat`. No debe ser un volumen *thin*, que no garantiza nada.

## 4. API S3

### Operaciones

- **Buckets:** crear, borrar, listar, comprobar y consultar región.
- **Objetos:** subir, descargar con rangos, consultar cabeceras, copiar, borrar uno o varios y listar (V1 y V2) con paginación.
- **Multipart:** crear, subir parte, completar, abortar, listar partes y listar subidas.
- **URLs prefirmadas:** son la forma de compartir. Las genera tu API de encima.

Completar un multipart une manifiestos en el motor, sin volver a copiar los datos.

### Firma e integridad

- SigV4 en cabecera, en URL y en streaming.
- Los SDK de AWS recientes añaden sumas CRC por defecto y envían el cuerpo como `aws-chunked`. Hay que soportarlo desde el principio: un servidor que lo ignore guarda ficheros corruptos.
- Se calcula MD5 para el `ETag`, porque los clientes lo usan para verificar.

### Credenciales

SigV4 obliga a que la API conozca la clave secreta; Ory no puede hacer esa comprobación.
**Decidido:** pares de claves en un *Secret* de Kubernetes, con acceso total y sin usuarios.
Tu API con Ory tendrá una de esas claves y decidirá a quién entrega URLs prefirmadas.

### Base del código

Express 5 + inversify 8 + vitest, con la misma organización que Bia: `ContainerModule` y `*.tokens.ts` por módulo,
controladores con `routes`, middlewares como clases, `crosscutting/` y respuestas como clases.

Se parte del `http-server` de Bia, no del paquete `server-over-express`, con estos cambios:

- **Sin `express.json()` global.** En S3 el cuerpo es el fichero. Un parser global consume los `.json` antes de guardarlos.
- Método `HEAD` propio: por defecto Express lo resuelve ejecutando el `GET` entero.
- `requestTimeout` desactivado para subidas: Node corta por defecto a los 5 minutos.
- Respuestas y errores en XML, con los códigos de S3.
- La clave del objeto se lee de la URL en crudo: puede llevar `/`, `//` y caracteres codificados, y la firma depende de ello.

El contrato OpenAPI de Bia no se aplica aquí: el contrato es el de S3.

## 5. Coordinación entre PostgreSQL y motor

- **Subir:** primero el motor confirma el blob y después PostgreSQL guarda el nombre. Si se corta en medio, queda un blob huérfano, nunca un nombre que apunte a nada.
- **Borrar o sobrescribir:** en una misma transacción se quita el nombre y se apunta el blob como pendiente de borrar. Un proceso lo borra después y reintenta si falla.
- **Limpieza:** una revisión periódica elimina huérfanos con más de 24 h.

### Si se pierde PostgreSQL

Cada manifiesto guarda también bucket, nombre y tipo de contenido. El motor no los interpreta, pero permiten **reconstruir la base de datos desde el disco**. Decidido: entra en la v1.

## 6. Kubernetes

- Motor: `StatefulSet` de una copia. API: `Deployment` escalable.
- Volumen: PV estático `hostPath` con `Retain`, como el resto de tu cluster.
- PostgreSQL: el que ya tienes (17), con su propio rol y base de datos. En un servidor ya creado hay que darlos de alta a mano.
- El motor solo es accesible desde dentro del cluster.
- Consecuencia de usar disco local: el motor queda atado a ese nodo. Si el nodo cae, no hay servicio hasta que vuelva.
- **Cloudflare Tunnel:** desde fuera, cada petición está limitada a 100 MB en el plan gratuito. Las subidas grandes necesitan partes menores (en rclone, bajar también `--s3-upload-cutoff`). Dentro de casa conviene ir directo a Traefik.
- Métricas y estado se leen de contadores en memoria, nunca recorriendo el disco. Van en un puerto propio, para poder abrirlo sin dar acceso a los datos.

### Copias de seguridad

Las hace quien despliega, con su herramienta. Block IO se compromete a que sean fáciles y correctas:

- Basta con copiar la carpeta de contenedores, **sin parar el servicio**. El índice y PostgreSQL se reconstruyen.
- Lo que ya estaba guardado al empezar la copia llega entero (probado copiando mientras se sube, se borra y se limpia). Lo que se suba durante la copia puede faltar en ella.
- Los contenedores llenos no cambian nunca, así que una copia incremental (restic, rsync) solo lleva lo nuevo.
- Tras una limpieza, los contenedores viejos se conservan un tiempo configurable (24 h por defecto). Sin esa espera, una copia en curso podría perder chunks que se estaban moviendo. Una copia que tarde más necesita un plazo mayor.
- Para comprobar una copia restaurada: arrancar el servicio sobre ella y `POST /maintenance/verification`.

Riesgo aceptado: un solo disco, sin réplicas. Con deduplicación, un chunk dañado puede afectar a varios ficheros, y con diferencias también a los que lo usan de base. Volver a subir el contenido dañado los repara todos.

## 7. Fases

| Fase | Resultado | Se da por buena cuando |
|---|---|---|
| 0 | Medición con ficheros reales | **Hecha**, sección 8 |
| 1 | Motor como librería | **Hecha**, sección 9. Supera cortes forzados en cualquier punto de la escritura sin perder nada confirmado |
| 2 | Motor como servicio HTTP | **Hecha**, sección 10. Sube y baja un fichero mayor que la RAM con memoria estable |
| 3 | API S3 básica | `rclone sync` y `rclone check` sin diferencias |
| 4 | Multipart y URLs prefirmadas | SDK oficial de AWS y rclone con ficheros grandes y subidas simultáneas |
| 5 | k3s (hasta entonces, todo en el portátil) | Tus 11 GB de música dentro, base de datos reconstruida desde disco y copia restaurada |

Objetivo de rendimiento: el motor debe superar con holgura 50 MB/s por subida en SSD, para que el límite sea la red.

## 8. Fase 0: medición con tus ficheros

Espacio ocupado respecto al original, tras deduplicar y comprimir (zstd 3). Medido el 2026-12-24, solo lectura.

| Muestra | Leído | Fichero entero | 64 KiB | 128 KiB | 256 KiB |
|---|---|---|---|---|---|
| Música, completa: solo deduplicar | 11,6 GiB | 99,94 % | 94,4 % | 94,7 % | 95,6 % |
| Música, 1 de cada 6 ficheros: deduplicar y comprimir | 2,0 GiB | - | 95,2 % | 95,3 % | 95,9 % |
| Películas, 8 MiB del centro de cada una | 1,1 GiB | 99,3 % | 99,4 % | 99,3 % | 99,3 % |
| Fotos de una red social, completas | 0,04 GiB | 98,8 % | 96,3 % | sin medir | 96,2 % |

Las filas de música no son comparables entre sí: al tomar uno de cada seis ficheros se pierden repeticiones.

Conclusiones:

- **Trocear sí sirve en la música.** Por fichero entero no se ahorra casi nada; por chunks, más de un 5 %.
- **En películas el ahorro es prácticamente nulo**, salvo ficheros repetidos. Hay dos con el mismo tamaño y los mismos primeros 8 MiB (1,6 GB cada uno).
- **128 KiB** ahorra casi lo mismo que 64 KiB con la mitad de índice.
- **Umbral del 2 %**: en música ahorra 0,65 puntos más que el 5 %, y bajar al 1 % ya no aporta casi nada.
- **Empaquetar en contenedores** ahorra un 8 % en las fotos, solo por no redondear cada fichero a 4 KiB.

Límites: de las películas solo se han leído fragmentos. El cortador de la prueba no es el definitivo, así que las cifras del motor variarán algo.

## 9. Fase 1: el motor

### Cómo se ha comprobado

- **Cortes de luz:** un disco simulado cuenta cada operación y corta en ella. Lo que no estaba sincronizado se pierde, se conserva o queda a medias al azar. Se prueba el corte en todas las operaciones de varias sesiones de trabajo (subir, borrar, unir, compactar, cerrar y abrir), también durante la recuperación y con varios hilos.
- **Fallos de disco sin corte:** lo mismo, pero falla una sola operación y el programa sigue o se reinicia.
- **Daños:** bytes cambiados, contenedores ilegibles, índice corrupto, ausente o de otro momento.
- **Las pruebas se han probado:** se quitó a propósito cada garantía del motor (17 variantes) y se miró si fallaban. Dos necesitaron una prueba dirigida, y una de ellas destapó un fallo real, ya corregido.
- **Diferencias:** los cortes y los fallos mezclan subidas con cadenas de 0, 1 y 4 y versiones parecidas: unos 5.000 puntos de fallo y 370.000 diferencias comprobadas. También se rompieron a propósito sus 14 garantías, y las pruebas detectan todas.

Límite: los cortes son simulados. En disco real se ha probado a matar el proceso, no a quitar la corriente.

### Medidas

Son de antes de las diferencias (3.5). Con ellas, subir música va un 10-15 % más lento: unos 60 MiB/s una a la vez y 100 MiB/s cuatro a la vez.

En el portátil (SSD SATA), con tu música, y todo comparado byte a byte (por hash) con el original:

| Qué | Resultado |
|---|---|
| Subida, una a la vez | 75 MiB/s |
| Subida, cuatro a la vez | 120 MiB/s |
| Descarga | más de 400 MiB/s |
| 1.307 fotos pequeñas (38 MiB), cuatro a la vez | 3,2 s |
| Memoria máxima | 66 MB |
| Espacio, 1,5 GiB de música | 89,2 % del original |
| Espacio, fotos | 96,9 % del original |
| Abrir tras cierre normal | 0,5 s |
| Abrir tras cierre brusco | 3,6 s |
| Reconstruir el índice de 1,4 GiB | 1,6 s |

La descarga se ha medido con los datos en memoria: en frío mandará el disco.
El 89,2 % no se compara con la sección 8, porque son otros ficheros. Para repetirlo: `examples/measure.rs`.

## 10. Fase 2: el servicio

Cómo se usa, sus rutas y sus métricas: [servicio.md](servicio.md). Aquí, el porqué.

### Decisiones

| Decisión | Motivo |
|---|---|
| Paquete aparte (`server/`) en este repositorio | El motor no sabe nada de HTTP, y se puede seguir usando como librería |
| Organizado como Bia | Módulos con controlador y servicio, `crosscutting/`, y los mismos nombres de errores y de campos en los logs |
| Un hilo por petición | Lo asíncrono de Rust es lo más difícil de leer. Queda encerrado en `http_server/`, y el resto se lee de arriba abajo |
| Máximo de transferencias a la vez | Acota la memoria. A las que sobran se les pide que reintenten, en vez de dejarlas esperando |
| El fichero va en el cuerpo, sin formularios | Es lo más simple de enviar sin cargarlo en memoria |
| Se lee el primer trozo antes de responder | Si está dañado, aún se puede contestar con un error. Después solo queda cortar la conexión |
| `/health-check` falla en solo lectura, pero no con el disco lleno | Reiniciar arregla lo primero. Lo segundo no |
| La última verificación se guarda en disco | Si no, un servicio que se reinicia cada pocos días no comprobaría nunca nada |
| Se cuentan los bytes de cada subida | Guardar medio fichero como si estuviera entero sería el peor fallo posible. La librería ya lo comprueba, y el servicio también |
| Las rutas inventadas no crean métricas | Cualquiera podría llenar la memoria del sistema de métricas |

Queda para la API: si se corta justo después de confirmar y antes de recibir la respuesta, el fichero existe y nadie sabe su id. Es el huérfano de la sección 5.

### Cómo se ha comprobado

- **51 pruebas**, casi todas con un cliente escrito a mano, que corta conexiones, miente en el tamaño y deja de leer o de enviar. También matan el programa mientras se sube, y todo lo confirmado sigue ahí.
- **Escrituras que fallan de verdad:** el sistema deja de permitir escribir a mitad de una subida. El servicio pasa a solo lectura, lo dice en `/health-check`, y al reiniciar está todo.
- **Disco lleno de verdad**, en un volumen de 300 MiB: rechaza subidas, sigue leyendo y borrando, y se recupera limpiando.
- **Las pruebas se han probado:** se rompieron a propósito 13 garantías, y las detectan todas. Dos necesitaron una prueba nueva o mejor.

Dos fallos que salieron así, ya corregidos: sin `MAX_SIZE` el motor llenaba el disco hasta bloquearse, y una orden de parar justo al arrancar lo mataba de golpe.

### Medidas

Dentro de Docker, en el portátil (SSD SATA, 15,5 GiB de RAM):

| Qué | Resultado |
|---|---|
| Fichero de 17 GiB, con el contenedor limitado a 256 MB | Vuelve idéntico, con **29 MiB** de memoria como máximo |
| Subida de ese fichero | 287 MiB/s |
| Descarga | 341 MiB/s |
| 64 subidas a la vez de 16 MiB | 656 MiB de memoria |
| 64 descargas a la vez | hasta 574 MiB de memoria |
| Imagen de Docker | 5 MB, y 2,3 al descargarla |

El fichero de 17 GiB es 1 GiB al azar repetido 17 veces, para no llenar el portátil. Por eso sube tan rápido: casi todo está ya guardado. Con datos nuevos manda lo medido en la sección 9.

### La imagen

Cómo se publica: [publicar.md](publicar.md). Aquí, el porqué de cómo está hecha.

| Decisión | Motivo |
|---|---|
| Parte de `scratch`, con todo dentro del programa | Antes llevaba Debian: 79 MB para un programa de 5. Y cada fallo de seguridad de Debian obligaba a actualizarla |
| La librería de C de Debian (glibc), no la de Alpine (musl) | Es la misma con la que se prueba y se midió. La de Alpine suele ir peor con muchos hilos pidiendo memoria, y no se ha medido aquí |
| Sin UPX | Ahorraría 0,5 MB al descargar, a cambio de descomprimirlo en memoria en cada arranque |
| ARM se compila desde PC, sin emular | Emular el procesador tarda muchas veces más |
| Las pruebas van en el Dockerfile | Son las mismas en tu equipo, en Forgejo y en GitHub, con la misma versión de Rust |

Al estar todo dentro, el programa no puede buscar nombres de otras máquinas, solo direcciones. No lo necesita: nunca se conecta a nada.

Comprobado: misma velocidad que con la imagen anterior; sin root, con el disco del contenedor en solo lectura y 256 MB. La de ARM, solo con un emulador: arranca, guarda, devuelve lo mismo y para bien.

## 11. Pendiente

- Capacidad final del SSD (en camino). Solo afecta a la configuración.
