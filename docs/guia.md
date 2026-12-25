<p align="center">
  <img alt="Block IO" src="../assets/hero.svg" width="100%">
</p>

# Guía de Block IO

Para entender qué hace el motor y por qué, sin saber Rust. Se lee en unos 10 minutos.

**Contenido:**
[Qué es](#-qué-es) ·
[Palabras clave](#-palabras-clave) ·
[Guardar](#-guardar-un-fichero) ·
[Diferencias](#-diferencias-entre-trozos-parecidos) ·
[Cortes de luz](#-cortes-de-luz) ·
[Leer](#-leer) ·
[Borrar](#-borrar) ·
[El disco](#-qué-hay-en-el-disco) ·
[Copias](#-copias-de-seguridad) ·
[Ahorro](#-cuánto-ahorra) ·
[Usarlo](#-cómo-se-usa) ·
[Problemas](#-si-algo-va-mal) ·
[El código](#-mapa-del-código)

## 📦 Qué es

Block IO será un almacenamiento como S3 para tu propio servidor. Tiene varias piezas, y **este repositorio es solo el motor**: lo que guarda los datos en el disco, y un servicio HTTP para usarlo.

<img alt="Tus programas hablan S3 con la API, que usa PostgreSQL para los nombres y el motor para el contenido. Solo el motor toca el disco." src="../assets/es/pieces.svg" width="100%">

El motor recibe bytes y devuelve un identificador, como quien deja el abrigo y se lleva una ficha.
No sabe cómo se llama el fichero, de quién es ni en qué bucket está. De eso se encargará la API.

**Hoy** el motor funciona y está probado. Se puede usar desde un programa en Rust, o por HTTP con [su servicio](servicio.md).
La API S3 viene después.

## 📖 Palabras clave

| Palabra | Qué es |
|---|---|
| **Blob** | Un fichero guardado. Se conoce por su identificador, no por su nombre |
| **Trozo** (*chunk*) | Un pedazo de un fichero, de 32 a 512 KiB. De media, unos 128 KiB |
| **Hash** | La huella dactilar de un trozo. Dos trozos iguales tienen la misma |
| **Contenedor** | Un fichero de 1 GiB en el que se van poniendo trozos, uno detrás de otro |
| **Manifiesto** | La lista de trozos de un blob, en orden. Es la receta para volver a montarlo |
| **Índice** | La agenda: dice en qué contenedor y posición está cada trozo |
| **Diferencia** | Un trozo guardado como «igual que aquel otro, salvo esto» |
| **Base** | El trozo con el que se compara una diferencia |

## 🧱 Guardar un fichero

<img alt="El fichero se corta en trozos. Los que ya están guardados solo se apuntan, de los que se parecen a otro se escribe la diferencia y los nuevos se comprimen y se escriben." src="../assets/es/save.svg" width="100%">

1. **Se corta en trozos.** El corte lo decide el propio contenido, no una medida fija. Así, si añades algo al principio de un fichero, los trozos de después salen iguales y no hay que volver a guardarlos.
2. **Se calcula el hash de cada trozo** y se busca en el índice.
3. **Si ya está, solo se apunta.** Da igual que venga de otro fichero o de otro bucket.
4. **Si se parece a otro, se guarda la diferencia**, siempre que ocupe al menos un 25 % menos.
5. **Si es nuevo, se comprime.** Si comprimirlo no ahorra al menos un 2 %, se guarda tal cual.

## 🪄 Diferencias entre trozos parecidos

Si cambias una línea de un fichero, el trozo que la contiene ya no es idéntico al anterior.
Sin diferencias habría que guardarlo entero otra vez.

<img alt="Con max_chain 1 cada diferencia apunta a un trozo completo. Con max_chain 3 cada una apunta a la anterior." src="../assets/es/differences.svg" width="100%">

A cambio, una diferencia no se puede leer sola: necesita su base. Si la base se daña, fallan todos los que dependen de ella.
Por eso el límite se elige **en cada subida**, con `max_chain`:

| `max_chain` | Cuándo usarlo |
|---|---|
| `0` | Quieres que cada trozo se pueda leer solo |
| `1` (por defecto) | Casi siempre |
| `2` a `32` | Datos que puedas perder. En las pruebas solo ahorró un 2-3 % más |

**Un fichero importante nunca depende de una cadena larga de otro.** Si coincide un trozo que necesita más cadena de la permitida, el motor lo guarda otra vez, completo.

## ⚡ Cortes de luz

Cuando un programa escribe, los datos pueden quedarse un rato en memoria antes de llegar al disco. Si se va la luz, se pierden.
El motor obliga al disco a confirmar **dos veces** antes de decir que un fichero está guardado:

<img alt="Se escriben los trozos y el disco confirma, después se escribe la lista de trozos y el disco vuelve a confirmar. Solo entonces se responde que está guardado." src="../assets/es/power-cut.svg" width="100%">

Son dos y no una para que nunca haya una lista que hable de trozos que no llegaron.

Al volver a abrir, el motor lee lo último que se escribió, se queda con lo que está completo y descarta el resto. No hay que hacer nada a mano.

**Hasta dónde está probado:** en miles de cortes sobre un disco simulado, y matando el proceso en un disco real. No se ha probado desenchufando el ordenador.

## 🔎 Leer

El motor busca el manifiesto, lee los trozos en orden y los va entregando. Se puede pedir solo una parte, y entonces lee solo los trozos de esa parte.

Antes de entregar un trozo comprueba su hash. **Si no coincide, da un error**: nunca entrega datos dañados como si fueran buenos.

Si alguien borra el fichero mientras lo descargas, la descarga termina bien.

## 🧹 Borrar

Borrar es inmediato, pero el sitio no vuelve al momento. Sus trozos pueden estar en uso por otros ficheros, y además están en medio de un contenedor.

<img alt="Borrar deja huecos. La limpieza copia lo que se usa a un contenedor nuevo y el viejo se borra a las 24 horas." src="../assets/es/cleaning.svg" width="100%">

- La limpieza se pide con `maintain()`. El [servicio](servicio.md) la lanza solo cada hora. Si usas el motor desde Rust, tienes que llamarla tú.
- El contenedor viejo se borra en la primera limpieza que haya después de esas 24 horas.
- Solo limpia contenedores ya llenos, nunca aquel en el que se está escribiendo.
- El motor siempre reserva sitio para limpiar, aunque se alcance el máximo configurado.

## 💽 Qué hay en el disco

```
storage/
├── containers/          ← tus datos: lo único que hay que copiar
│   ├── 0000000001.bio
│   ├── 0000000002.bio
│   └── lock
└── index/               ← se puede volver a crear
    ├── index.redb
    └── lock
```

- Cada `.bio` ocupa 1 GiB **desde el principio**, aunque esté casi vacío. Así el sitio ya está asegurado.
- `lock` impide que dos programas abran la misma carpeta a la vez.
- Si falta el índice o está dañado, el motor lo crea de nuevo al abrir, leyendo los contenedores.

## 🛟 Copias de seguridad

El motor guarda **una sola copia** de tus datos. Si el disco muere, hace falta una copia de seguridad.

- Copia la carpeta `containers/`, sin parar nada. Es suficiente.
- Lo que ya estaba guardado al empezar llega entero. Lo que se suba **mientras** se copia puede faltar en esa copia.
- La copia tiene que tardar menos de 24 horas. Si necesitas más, sube `retired_time`.
- Un contenedor lleno no vuelve a cambiar, así que herramientas como restic o rsync solo copian lo nuevo.
- Para restaurar, pon la carpeta en su sitio y abre el motor. Después, `verify()` lo lee todo y dice si está bien.

## 💾 Cuánto ahorra

<img alt="Espacio en disco respecto al original: copias mensuales de un proyecto 7 %, proyectos propios 3 %, música 94 %, fotos 96 %." src="../assets/es/space.svg" width="100%">

| Datos | Original | En disco |
|---|---:|---:|
| 12 copias mensuales de un proyecto, cada una en un `.tar` | 1.737 MiB | **120 MiB** |
| 3 proyectos, una copia por commit | 720 MiB | **20 MiB** |
| Música | 1.024 MiB | **968 MiB** |
| Fotos de WhatsApp | 410 MiB | **395 MiB** |

- **Ahorra mucho** con copias, versiones y código.
- **No ahorra casi nada** con música, fotos y películas: ya vienen comprimidas y cada una es distinta.

Las copias se sacaron del historial de git de proyectos reales. No son copias de seguridad hechas en su día.

## 🚀 Cómo se usa

Por HTTP, desde cualquier lenguaje: está en [el servicio](servicio.md). Lo que sigue es para usarlo dentro de un programa en Rust.

El ejemplo completo está en [`examples/quick_start.rs`](../examples/quick_start.rs):

```bash
cargo run --example quick_start
```

Todo lo que se puede hacer:

| Función | Qué hace |
|---|---|
| `Engine::open` | Abre una carpeta, o la crea. Se recupera sola tras un corte |
| `store` | Guarda un fichero de una vez |
| `create`, `write`, `commit` | Guarda un fichero por partes y eligiendo cómo. Hasta que termina `commit`, no existe |
| `join` | Une varios blobs en uno, sin copiar los datos |
| `read` | Lee un blob, o solo una parte |
| `info` | Tamaño, fecha y los datos extra que guardaste con él |
| `list` | Lista los identificadores, por páginas |
| `delete` | Borra un blob |
| `maintain` | Recupera el sitio de lo borrado |
| `verify` | Lo lee todo y comprueba que está bien |
| `stats` | Cuántos blobs hay y cuánto ocupan |
| `close` | Guarda el índice. Si no se llama, no se pierde nada, pero abrir tarda más |

Y las opciones que más te pueden interesar, en [`engine_options.rs`](../src/engine/engine_options.rs):

| Opción | Por defecto | Para qué |
|---|---|---|
| `max_size` | sin límite | Lo máximo que pueden ocupar los contenedores, al menos 3. El índice va aparte. Sin él, para cuando el disco está casi lleno |
| `container_size` | 1 GiB | Tamaño de cada contenedor |
| `compression_level` | 3 | Más alto ocupa algo menos y va mucho más lento |
| `garbage_percent` | 30 | Con cuánta basura se limpia un contenedor |
| `retired_time` | 24 horas | Cuánto espera un contenedor viejo antes de borrarse |

## 🩹 Si algo va mal

| Error | Qué ha pasado | Qué hacer |
|---|---|---|
| `NoSpace` | Disco lleno, o se ha llegado a `max_size` | Borrar y llamar a `maintain()`, y otra vez pasadas 24 horas |
| `ReadOnly` | Una escritura falló, y el motor ya no se fía de ese disco | Revisar el disco y volver a abrir. Mientras tanto se puede leer |
| `AlreadyOpen` | Otro programa tiene abierta la carpeta | Cerrar el otro |
| `ChunkDamaged` o `ChunkMissing` | El disco ha perdido o cambiado un trozo | Volver a subir ese contenido: arregla todos los ficheros que lo usan. O restaurar la copia |
| `BlobNotFound` | Ese identificador no existe o se borró | Comprobar el identificador |

Para saber qué ficheros están afectados por un daño, `verify()` devuelve la lista.

## 🧭 Mapa del código

| Carpeta | De qué se encarga |
|---|---|
| [`src/engine/`](../src/engine) | Lo que usas desde fuera: subir, leer, borrar, limpiar, recuperar y comprobar |
| [`src/chunk/`](../src/chunk) | Cortar, calcular el hash, comprimir y encontrar parecidos |
| [`src/container/`](../src/container) | El formato de los ficheros `.bio` |
| [`src/index/`](../src/index) | La agenda de dónde está cada trozo |
| [`src/blob/`](../src/blob) | Los identificadores y los manifiestos |
| [`src/disk/`](../src/disk) | Lo único que toca el disco de verdad |
| [`tests/`](../tests) | Uso normal, cortes de luz, daños y diferencias |

Para seguir:

- [El servicio](servicio.md): arrancarlo, sus rutas, sus métricas y qué vigilar.
- [Guía de estilo](estilo.md): cómo leer este Rust si vienes de TypeScript, y por qué fichero empezar.
- [Diseño](diseno-v1.md): el porqué de cada decisión, todas las medidas y las fases que quedan.
