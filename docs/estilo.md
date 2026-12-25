# Guía de estilo de Block IO

Sacada de `diskio-core`, `diskio-server` y Bia. Donde difieren manda Bia, que es lo más reciente. El objetivo es que puedas leer el motor en Rust sin conocer Rust a fondo.
Cuando la costumbre de Rust y la legibilidad choquen, gana la legibilidad, salvo que cueste seguridad o rendimiento medible.

## Tu estilo, y cómo se traslada

| Lo que haces en TypeScript | En el motor |
|---|---|
| Una clase por fichero: `diskio-file-smart.class.ts` | Un `struct` por fichero, con todos sus métodos: `blob_writer.rs` |
| Comentarios cortos en inglés. En diskio, uno por paso; en Bia, solo el porqué | En el motor, uno por paso, porque Rust te es nuevo. En la API, como en Bia |
| Funciones puras en su fichero: `to-relation-tuple.function.ts` | Funciones sueltas en su módulo, sin estado |
| Interfaz + token por servicio, inyectados con inversify | Dependencias por constructor (`new`), sin contenedor de inyección |
| Comprobar primero y salir pronto con `throw` | Igual, con `return Err(...)` |
| Nombrar los pasos intermedios: `cleaned`, `remaining`, `toWrite` | Igual: `cleaned`, `remaining`, `to_write` |
| Funciones que se leen de arriba abajo | Igual; sin encadenar más de dos o tres operaciones |
| `fromModel`, `toDomain`, `toApi` | `from_bytes`, `to_bytes` |
| Carpetas por funcionalidad | Módulos por funcionalidad: `disk/`, `container/`, `chunk/`, `blob/`, `index/`, `engine/` |
| Constantes en mayúsculas con el porqué al lado: `MIN_SIZE // 32 KiB` | Igual |
| Errores con nombre: `NotFoundError` | Un único `EngineError` con casos con nombre |
| Sangría de 4 espacios | Igual (es lo normal en Rust) |

La API en TypeScript sigue la organización de Bia: un módulo por funcionalidad con `controllers`, `services`, `interfaces`, `middlewares`, `functions` y `*.tokens.ts`, `spec` junto a cada fichero y 80 % de cobertura mínima.

## El servicio, comparado con Bia

| En Bia | En `server/` |
|---|---|
| `server.ts` crea todo e inyecta | `app.rs` crea cada servicio y se lo pasa al siguiente con `new` |
| `action: this.get.bind(this)` | `action: bind(&self, BlobController::get)` |
| `async get(request, response)` | `fn get(&self, request) -> HTTPResponse`. Sin `async`: cada petición tiene su hilo y puede esperar |
| `next()` en un middleware | Devolver `None`. Devolver una respuesta (`Some`) corta ahí |
| `new NotFoundHTTPResponse(...)` | `HTTPResponse::not_found(...)` |

## Lo que se evita en Rust

- Macros propias.
- Genéricos y *traits* sin al menos dos usos reales.
- Tiempos de vida (`'a`) en funciones públicas, si se pueden evitar.
- `unsafe`. Si una llamada al sistema lo exige, va aislada en un fichero y explicada.
- `unwrap()` fuera de los tests: detiene el programa.

## Lo que no se hereda

- **Errores silenciados** (`withoutError`, `catch { }`). Han ocultado fallos reales. Todo error se devuelve o se registra.
- **Versiones duplicadas `x` y `xSync`.** Una sola.
- **Comentarios que ya no coinciden con el código.** Si cambia el paso, cambia el comentario.
- **Acceso a campos privados** como `file['fh']`.

## Por dónde empezar a leer

1. `src/engine/engine.rs`: todo lo que se puede hacer con el motor.
2. `src/engine/blob_writer.rs` y `src/engine/core.rs`: una subida de principio a fin.
3. `src/engine/recovery.rs`: qué pasa al abrir tras un corte.
4. `src/chunk/chunk_sketch.rs` y `src/chunk/chunk_codec.rs`: cómo se encuentran y se guardan los trozos parecidos.
5. `src/engine/compactor.rs`: lo más delicado. Mejor al final.

Del servicio:

1. `server/src/blob/blob_controller.rs`: las rutas y lo que responde cada una.
2. `server/src/app.rs`: cómo se junta todo.
3. `server/src/crosscutting/http_server/http_server.rs`: lo más difícil, porque es lo único asíncrono. Se puede dejar para el final.

## Ejemplo de cómo se lee

Simplificado, para practicar la sintaxis.

```rust
impl ChunkReader {
    pub fn read(&self, hash: &ChunkHash) -> Result<Vec<u8>, EngineError> {
        // Look for the chunk in the index
        let found = self.index.find(hash)?;
        // Check if the chunk exists
        let Some(location) = found else {
            return Err(EngineError::ChunkNotFound);
        };
        // Read the bytes as they are on disk
        let stored = self.containers.read(&location)?;
        // Restore the original bytes
        let original = if location.compressed {
            decompress(&stored, location.original_size)?
        } else {
            stored
        };
        // Verify the content before returning it
        if ChunkHash::of(&original) != *hash {
            return Err(EngineError::ChunkCorrupted);
        }

        Ok(original)
    }
}
```

Lo único que no existe en TypeScript:

- `Result<A, B>`: devuelve `A` si va bien o el error `B`. No hay excepciones.
- `?` al final: si falla, sal de la función y devuelve ese error.
- `let Some(x) = y else { ... }`: si `y` está vacío, ejecuta el bloque; si no, usa `x`.
- `&`: se presta el dato para leerlo, sin copiarlo.
- `lock(...)` o `state()`: espera su turno para tocar datos compartidos entre hilos. Se suelta al salir del bloque o con `drop(...)`.
