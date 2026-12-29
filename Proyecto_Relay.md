# Relay — Plataforma de comunicación privada en tiempo real

**Documento de definición técnica y funcional**  
**Estado:** especificación técnica y funcional para agentes de desarrollo (revisión 3)  
**Última revisión:** 27 de diciembre de 2026

> Relay es un nombre provisional. El documento define la aplicación, sus objetivos y su arquitectura sin depender de ningún servicio o proveedor de despliegue.

## 0. Guía de uso para agentes de desarrollo

Este documento es la especificación de referencia del producto. Define qué se debe construir, qué decisiones deben preservarse y qué comportamientos constituyen una implementación aceptable. No es un guion paso a paso ni una lista obligatoria de archivos, clases o funciones.

### 0.1. Interpretación de las decisiones

- **Obligatorio (MUST):** requisito funcional, arquitectura, contrato público, comportamiento de seguridad o invariante que debe respetarse.
- **Preferido (SHOULD):** estrategia recomendada que puede cambiarse por una alternativa equivalente si se justifica técnicamente.
- **Opcional (MAY):** herramienta o mecanismo que puede incorporarse cuando aporte valor concreto, sin obligación de añadir dependencias innecesarias.
- **Futuro:** capacidad que condiciona las interfaces actuales, pero no obliga a implementarla durante el MVP.

Los algoritmos consolidados constituyen la base de diseño; no es necesario volver a demostrar su utilidad. Los parámetros específicos de rendimiento y las configuraciones numéricas orientativas podrán ajustarse. Los agentes tienen libertad para elegir estructuras de datos, dependencias auxiliares, patrones, nombres, métodos, organización interna y detalles de implementación, siempre que se mantengan las decisiones de arquitectura y los criterios de aceptación. No sustituir tecnologías centrales o contratos externos sin aprobación del responsable del proyecto.

### 0.2. Forma de trabajar

1. Leer esta especificación, las instrucciones del repositorio, los ADR vigentes y el estado real del código. No asumir que una funcionalidad descrita ya existe.
2. Construir incrementos verticales funcionales. Reutilizar bibliotecas consolidadas y evitar código duplicado, dependencias redundantes y abstracciones prematuras.
3. Mantener compatibilidad de protocolos y datos; si se requiere un cambio incompatible, explicar su alcance y proponer una migración.
4. Añadir pruebas de comportamiento, fallos y regresiones apropiadas. No repetir pruebas teóricas de algoritmos ampliamente conocidos.
5. Documentar decisiones duraderas en ADR cuando afecten arquitectura, seguridad, dependencias críticas, interoperabilidad o contratos públicos. No generar un ADR para cada detalle local.
6. Comunicar resultados reales, desviaciones, riesgos y pendientes. No presentar metas de diseño como resultados medidos.

El código deberá usar nombres descriptivos, mantener responsabilidades claras y evitar comentarios redundantes. Los comentarios y docstrings se escribirán en inglés; la documentación funcional podrá escribirse en español.

### 0.3. Decisiones vinculantes

| ID | Decisión |
|---|---|
| ARCH-01 | Rust como lenguaje principal del cliente, servidor principal y componentes multimedia propios. Se permite reutilizar componentes nativos C/C++ mediante FFI segura. |
| ARCH-02 | Cliente Iced, backend Axum/Tokio, PostgreSQL central y SQLite local. Windows es la primera plataforma soportada. |
| ARCH-03 | Monolito modular del plano de control y SFU separada lógicamente del mismo; sin límite arquitectónico de dos usuarios ni distribución prematura. |
| ARCH-04 | HTTPS REST/JSON para administración; WSS binario con Protobuf para eventos, comandos interactivos y señalización; WebRTC/RTP/SRTP para audio y vídeo. |
| ARCH-05 | Los motores multimedia no dependen del renderizado, de la persistencia local ni de la velocidad de la interfaz. |
| ARCH-06 | Autorización en el servidor, cifrado de transporte, cuotas, privacidad de capturas y manejo seguro de credenciales desde el MVP. No diseñar criptografía ni códecs propios. |
| ARCH-07 | Independencia del proveedor de alojamiento; configuración externa y contratos estables. No introducir infraestructura distribuida sin necesidad real. |
| ARCH-08 | Preservar voz y estabilidad antes que calidad visual. Optimización medible, degradación controlada y operaciones de usuario verificables. |

## 1. Descripción del proyecto

Relay es una plataforma de comunicación privada, autoalojable y multiplataforma, orientada principalmente a grupos de amigos que necesitan conversar, intercambiar mensajes y compartir contenido mientras juegan o realizan otras actividades. Surge de la necesidad de contar con una alternativa a las plataformas de comunicación convencionales que permita controlar los datos, la infraestructura y el comportamiento de la aplicación.

El proyecto se desarrollará principalmente en Rust. La intención no es replicar una aplicación existente, sino construir una plataforma con identidad propia, enfocada en la experiencia de comunicación, el bajo consumo de recursos, la baja latencia y la estabilidad de las conexiones.

Aunque inicialmente se utilizará entre dos personas, su arquitectura debe admitir múltiples usuarios, comunidades, canales y salas simultáneas. No se implementarán restricciones estructurales basadas en la cantidad inicial de usuarios, pero tampoco se introducirá infraestructura distribuida antes de que sea necesaria.

## 2. Objetivos

### 2.1. Objetivo general

Desarrollar una aplicación de comunicación de escritorio que permita establecer conversaciones de texto, voz y vídeo en tiempo real con un bajo impacto sobre los recursos del equipo, y cuya arquitectura pueda evolucionar conforme aumente el número de usuarios.

### 2.2. Objetivos específicos

- Construir un cliente de escritorio nativo, moderno y ligero, sin depender de Electron ni de un navegador embebido.
- Implementar un backend concurrente y un protocolo de comunicación versionado.
- Ofrecer conversaciones de voz grupales con baja latencia, control individual de volumen y manejo de condiciones de red variables.
- Permitir compartir pantallas y ventanas, incluyendo audio del sistema cuando la plataforma lo permita, con calidad configurable y aceleración por hardware.
- Mantener los datos bajo control de quienes administran el servicio, sin publicidad ni telemetría externa obligatoria.
- Diseñar los componentes para que puedan ejecutarse juntos o separarse posteriormente sin cambiar el protocolo público ni la experiencia de los usuarios.
- Medir el rendimiento mediante pruebas reproducibles, en lugar de asumir que el uso de Rust garantiza por sí solo una aplicación optimizada.

## 3. Principios de diseño

| Principio | Aplicación práctica |
|---|---|
| Rendimiento medible | Presupuestos de CPU, RAM, GPU, latencia y ancho de banda; adopción directa de mecanismos consolidados y profiling para ajustar parámetros y detectar cuellos de botella reales. |
| Comunicación en tiempo real | El audio y vídeo tienen prioridad sobre tareas no críticas y no dependen de consultas periódicas a la API. |
| Simplicidad operativa | Pocos procesos bien delimitados inicialmente; sin microservicios artificiales ni dependencias distribuidas innecesarias. |
| Escalabilidad evolutiva | Salas y participantes independientes, estado explícito y asignación de sesiones multimedia a nodos. |
| Privacidad y seguridad | Acceso por invitación a comunidades privadas, autenticación, autorización, comunicaciones cifradas y políticas de retención. |
| Portabilidad | Protocolos estándar, configuración externa y ausencia de acoplamiento obligatorio a un proveedor. |
| Modularidad | La interfaz gráfica, el procesamiento multimedia, la red y el dominio no dependen innecesariamente entre sí. |

## 4. Alcance funcional

### 4.1. Primera versión utilizable (MVP)

La primera versión permitirá que un grupo privado se autentique, entre a una comunidad y converse por texto y voz. Debe admitir más de dos participantes en una sala desde su implementación inicial.

| Área | Funcionalidades |
|---|---|
| Identidad y acceso | Cuentas, inicio y cierre de sesión, invitaciones restringidas, nombres de usuario y gestión de sesiones. |
| Comunidades | Comunidades privadas por defecto, publicación voluntaria, búsqueda de comunidades públicas, miembros, canales de texto y salas de voz. |
| Amigos | Búsqueda por nombre de usuario exacto y solicitudes de amistad entre cuentas de la misma instancia. |
| Permisos | Propietario, administrador y miembro; permisos de acceso a canales y expulsión de participantes. |
| Chat | Envío de mensajes en tiempo real, historial paginado, confirmación de envío y recuperación tras reconexión. |
| Voz | Entrada y salida de salas grupales, selección de dispositivos, silenciamiento, control de volumen individual, detección de actividad de voz y Push-to-Talk. |
| Presencia | Indicadores de disponibilidad, pertenencia a salas y participantes conectados. |
| Fiabilidad | Heartbeats, reconexión automática con backoff, manejo de errores y recuperación del estado de la sesión. |
| Configuración | Preferencias de audio, atajos globales, comportamiento de la ventana y funcionamiento desde la bandeja del sistema. |
| Experiencia offline | Inicio desde caché local, historial reciente, sincronización y mensajes pendientes. |
| Diagnóstico | Estado de sesión, errores accionables, dispositivo activo y métricas básicas de calidad de conexión. |

### 4.2. Siguiente versión: comunicación multimedia avanzada

- Compartir pantalla completa o una ventana, con selección explícita de la fuente.
- Compartir audio del sistema o de una aplicación cuando el sistema operativo y el método de captura lo permitan.
- Calidad configurable: resolución, fotogramas por segundo y bitrate, con adaptación a la red.
- Codificación y decodificación de vídeo por hardware cuando exista soporte compatible.
- Cámara y videollamadas grupales.
- Cancelación de ruido configurable, control automático de ganancia y cancelación de eco cuando se disponga de una implementación verificada.
- Envío de imágenes y archivos, con límites de tamaño y control de acceso.
- Mensajes directos y notificaciones de escritorio.

### 4.3. Mejoras posteriores

Búsqueda avanzada, diagnósticos especializados, modo compacto, perfiles avanzados de rendimiento, administración de comunidades, E2EE y distribución para otros sistemas operativos. Las actualizaciones firmadas forman parte de la primera versión estable; los diagnósticos básicos y la caché son parte del MVP.

Quedan fuera del alcance inicial las comunidades públicas masivas, tiendas, monetización, bots, integraciones sociales complejas, overlay dentro de juegos y aplicaciones móviles. No se descartan, pero no deben retrasar la validación del núcleo de comunicación.

## 5. Arquitectura del sistema

Se separarán el plano de control y el plano multimedia. Ambos podrán ejecutarse en un mismo equipo inicialmente. La separación es una decisión de software, no una obligación de distribuirlos físicamente.

```mermaid
flowchart TD
    A["Cliente de escritorio<br/>Rust + Iced"]
    B["Servidor principal<br/>Axum + Tokio"]
    C["Servidor multimedia<br/>SFU + WebRTC"]
    D[("PostgreSQL")]
    E["STUN / TURN"]
    F["Almacenamiento de archivos<br/>fase posterior"]
    A <-->|"HTTPS / WSS"| B
    A <-->|"WebRTC: audio y vídeo"| C
    B <-->|"Autorización y asignación de salas"| C
    B <--> D
    B <--> F
    A <-->|"ICE / retransmisión si se requiere"| E
    E <-->|"Transporte retransmitido"| C
```

### 5.1. Cliente de escritorio

Será responsable de la interfaz, el estado local de la aplicación, la comunicación con el backend, la captura de micrófono y pantalla, la reproducción de medios y las preferencias del usuario.

El motor de audio y vídeo se mantendrá separado de la interfaz gráfica. El cliente utilizará SQLite para persistencia local, historial reciente, preferencias y operaciones pendientes; PostgreSQL seguirá siendo la fuente de verdad central. Las responsabilidades, casos de fallo y criterios de aceptación del escritorio se amplían en la sección 14. Una ventana minimizada o cerrada a la bandeja no deberá detener la llamada activa ni mantener un renderizado continuo innecesario.

Windows será la primera plataforma oficialmente soportada, dado el enfoque en videojuegos. Se conservarán interfaces independientes de plataforma para facilitar soporte posterior en Linux y macOS. La disponibilidad de cada función deberá verificarse por sistema operativo; no se asumirá paridad automática.

### 5.2. Servidor principal

El backend será un monolito modular en Rust con responsabilidades bien delimitadas:

- Identidad, autenticación, sesiones, comunidades y permisos.
- Gestión de canales, mensajes, historial y presencia.
- Emisión de eventos en tiempo real.
- Señalización WebRTC, autorización de acceso a salas multimedia y asignación de nodos.
- Metadatos y control de acceso a archivos.
- Gestión de configuración y observabilidad.

Se utilizará HTTPS REST con JSON para operaciones administrativas y WebSocket seguro (WSS) con mensajes binarios Protobuf para eventos, comandos interactivos y señalización persistente. El servidor validará cada operación desde la identidad autenticada, sin confiar en identificadores o permisos enviados por el cliente.

Los mensajes se persistirán antes de confirmar su aceptación. Los eventos llevarán identificadores y versiones para permitir deduplicación y recuperación ordenada del historial cuando exista una interrupción.

### 5.3. Servidor multimedia

Se utilizará una arquitectura SFU (Selective Forwarding Unit). En ella, el participante publica un flujo multimedia y el servidor reenvía los paquetes a los participantes suscritos. El servidor no necesita decodificar, mezclar y recodificar cada flujo durante la operación normal.

Esta elección favorece las llamadas grupales, evita que cada cliente deba enviar una copia independiente a cada participante y permite controlar localmente el volumen de otros usuarios. No significa que el ancho de banda del servidor sea constante: la salida aumenta con el número de suscripciones y el bitrate.

La SFU debe manejar las salas como unidades de sesión, administrar las publicaciones y suscripciones, aplicar autorización, procesar eventos de conexión y ofrecer métricas de red. El protocolo permitirá que cada sala sea asignada a un nodo multimedia sin que los clientes conozcan la topología interna del sistema.

Se utilizará WebRTC como transporte multimedia, con RTP/RTCP, ICE, DTLS y SRTP donde corresponda. STUN ayudará al descubrimiento de rutas de conexión y TURN permitirá retransmitir el tráfico cuando las condiciones de red impidan una conexión directa al servidor multimedia. TURN es un mecanismo de conectividad, no un sustituto de la SFU.

No se desarrollarán protocolos criptográficos ni códecs propios. La implementación se apoyará en bibliotecas existentes y se verificará mediante pruebas de interoperabilidad.

### 5.4. Persistencia

PostgreSQL será la base de datos principal, con migraciones versionadas y consultas parametrizadas mediante SQLx. Se utilizará por su modelo relacional, transacciones, integridad referencial e índices, características apropiadas para usuarios, comunidades, membresías, canales y mensajes.

La presencia y las sesiones multimedia activas se mantendrán como estado temporal. Al iniciar con un solo nodo se podrán manejar en memoria; el almacenamiento compartido o la mensajería distribuida se incorporarán cuando existan múltiples instancias que realmente los necesiten.

Los archivos binarios no se almacenarán indiscriminadamente en las tablas de mensajes. Se diseñará una interfaz independiente de almacenamiento, con una implementación local inicial y posibilidad de incorporar almacenamiento de objetos compatible más adelante.

## 6. Tecnologías propuestas y justificación

| Tecnología | Responsabilidad | Motivo de elección |
|---|---|---|
| Rust | Cliente, backend y motor multimedia propios | Seguridad de memoria, control de recursos, concurrencia y generación de binarios nativos. |
| Cargo Workspace | Organización y dependencias | Permite separar aplicaciones y bibliotecas compartidas, manteniendo builds y pruebas coordinados. |
| Iced | Interfaz gráfica de escritorio | GUI reactiva escrita en Rust, sin WebView; permite mantener la lógica de interfaz y el núcleo nativo en un mismo ecosistema. |
| Tokio | Runtime asíncrono | Manejo concurrente de conexiones, tareas de red y temporizadores sin requerir un hilo dedicado por conexión. |
| Axum | Backend HTTP y WebSocket | Integración con Tokio y Tower, tipado, middleware y composición de rutas. |
| PostgreSQL | Persistencia central | Transacciones, integridad de relaciones y evolución del esquema sin depender de una base exclusiva del desarrollo local. |
| SQLite | Persistencia local del cliente | Caché acotada, arranque rápido e historial/operaciones pendientes tolerantes a desconexiones. |
| SQLx | Acceso a datos | Consultas SQL asíncronas y posibilidad de verificar consultas estáticas durante la compilación. |
| Serde + serde_json | Serialización REST y configuración | Formatos legibles para operaciones administrativas, configuración y diagnóstico. |
| Protocol Buffers (Protobuf) | Contratos binarios del protocolo interactivo | Evita nombres de campos repetidos en cada mensaje, proporciona esquemas explícitos y permite evolución compatible bajo reglas de versionado. |
| prost + prost-build | Implementación Protobuf en Rust | Generan tipos Rust desde archivos .proto compartidos; codifican y decodifican mensajes sin mantener serializadores manuales. |
| bytes | Buffers de red | Facilita compartir buffers inmutables y reducir copias innecesarias entre tareas. |
| WebSocket binario / WSS | Eventos, comandos y señalización | Canal bidireccional persistente y cifrado, con Protobuf como formato del mensaje. |
| tonic (futuro) | RPC entre servicios independientes | gRPC tipado sobre HTTP/2; no es necesario para la comunicación inicial del cliente ni para enviar audio/vídeo. |
| WebRTC | Transporte multimedia | Protocolos existentes para medios en tiempo real, conectividad y cifrado de transporte. |
| WebRTC.rs / str0m | Implementación WebRTC y SFU | Alternativas Rust que permiten evaluar el nivel de control, madurez, interoperabilidad y esfuerzo de integración. |
| CPAL | Captura y reproducción de audio | Acceso de bajo nivel a dispositivos y streams nativos, independientemente de la interfaz gráfica. |
| windows-rs y APIs nativas de Windows | Integración de plataforma | Complementan CPAL con Core Audio/WASAPI, Windows Graphics Capture, Direct3D y atajos según necesidad. |
| Opus | Códec de voz | Adecuado para voz interactiva, bitrate adaptable y mecanismos para afrontar pérdidas de paquetes. |
| RNNoise | Reducción de ruido | Supresión de ruido local mediante DSP y red recurrente; se integrará como opción de usuario. No sustituye la cancelación de eco. |
| Coturn | STUN/TURN | Implementación existente para resolver problemas de conectividad y retransmisión. |
| Tracing | Registro y observabilidad | Eventos estructurados, correlación de operaciones y diagnóstico de errores. |
| cargo-audit y cargo-deny (o equivalentes) | Seguridad de dependencias | Revisión de vulnerabilidades publicadas, licencias y políticas de la cadena de suministro. |
| Docker y Docker Compose | Entorno reproducible | Facilitan ejecutar y probar los servicios de forma consistente, sin ligarlos a un proveedor. |
| Git y CI | Control de versiones y calidad | Validación automática de formato, compilación, pruebas, seguridad y generación de artefactos. |

**Decisión multimedia:** WebRTC.rs será el punto de partida para el transporte y la SFU; str0m queda como alternativa si existen carencias de integración o rendimiento. Se adoptarán los mecanismos descritos en la sección 7 como requisitos de implementación, sin repetir estudios para demostrar que son útiles. Se comprobará específicamente qué mecanismos proporciona la versión elegida, cuáles requieren integración adicional y si sus APIs cubren el cliente nativo y la SFU. Una biblioteca WebRTC de bajo nivel no equivale necesariamente a un motor de audio completo.

H.264 será el perfil inicial para compartir pantalla por su amplia disponibilidad de aceleración por hardware; VP8 será una alternativa de interoperabilidad y AV1 una extensión cuando exista soporte suficiente de ambos extremos. En Windows se utilizarán Windows Graphics Capture para imagen y WASAPI para audio del sistema, con rutas de codificación por hardware mediante NVENC, Intel Quick Sync o AMD AMF según disponibilidad y fallback por software con menor calidad o tasa de cuadros. La meta es evitar copias GPU–CPU cuando las APIs lo permitan. No se requiere demostrar de nuevo la utilidad de la aceleración: se comprobarán compatibilidad, integración, impacto real sobre el juego y condiciones de licencia de cada códec.

## 7. Motor multimedia: algoritmos y mecanismos de calidad en tiempo real

### 7.1. Flujo de audio

El flujo de audio debe ser independiente del renderizado de la interfaz y del procesamiento del chat.

```mermaid
flowchart LR
    A["Micrófono / CPAL"] --> B["Buffer y adaptación<br/>de formato"]
    B --> C["DSP: ruido, ganancia,<br/>eco y actividad"]
    C --> D["Opus"]
    D --> E["WebRTC / SFU"]
    E --> F["Jitter buffer"]
    F --> G["Decodificación Opus"]
    G --> H["Mezcla y volumen local"]
    H --> I["Salida / CPAL"]
```

La configuración inicial será voz mono a 48 kHz, paquetes de 20 ms y bitrate objetivo adaptable de 32–64 kbps. Los parámetros se ajustarán según pérdida, capacidad y calidad; no se reinventará el códec. Se utilizarán buffers acotados y procesamiento fuera de los callbacks del dispositivo cuando corresponda. Se evitarán bloqueos, asignaciones dinámicas reiteradas y operaciones de entrada/salida en callbacks sensibles a tiempo real.

La recepción incorporará compensación del jitter, ocultación de pérdidas y sincronización de relojes de audio. Se contemplará el cambio de micrófono o auriculares sin cerrar toda la aplicación. La cancelación de eco se tratará por separado de la reducción de ruido.

### 7.2. Control de congestión y adaptación de bitrate

El transporte UDP evita la espera por la entrega ordenada de todos los paquetes propia de TCP, pero no garantiza por sí solo baja latencia ni estabilidad. Los medios tendrán control de congestión explícito, conforme a los requisitos de [RFC 8836](https://www.rfc-editor.org/rfc/rfc8836.html).

Se adoptará un controlador de la familia **Google Congestion Control (GCC)**, aprovechando una implementación existente del stack multimedia. Combina estimaciones basadas en variaciones del retardo y retroalimentación de entrega/pérdida. Una tendencia creciente de retardo indica posible acumulación en las colas de red; el controlador reduce su tasa de envío y la aumenta gradualmente cuando detecta margen. No se implementará un nuevo algoritmo de congestión desde cero.

Para alimentar el controlador se empleará feedback de transporte negociado por ambos extremos (por ejemplo, TWCC cuando esté disponible), estadísticas RTP/RTCP, RTT y pérdida. La SFU estimará la capacidad de cada ruta de salida independientemente, porque los participantes pueden tener conexiones diferentes. La estimación de bitrate alimentará un asignador que reserva presupuesto para voz y entrega el resto a vídeo.

Se utilizará **pacing** para espaciar los paquetes de medios y evitar ráfagas. Las colas de envío tendrán límites temporales; los paquetes de vídeo vencidos o descartables no deben retrasar el audio. No se aplicará una fórmula fija de incremento/decremento en paralelo a GCC: se integrará el controlador elegido y se respetarán sus señales.

| Mecanismo | Resultado esperado | Límite |
|---|---|---|
| GCC y estimación de ancho de banda | Reduce congestión y adapta calidad al enlace disponible. | No elimina la latencia de propagación ni crea capacidad física. |
| Pacing | Distribuye la salida en el tiempo y reduce ráfagas. | Requiere respetar el presupuesto de retardo. |
| Priorización de voz | Conserva inteligibilidad cuando la capacidad cae. | Puede reducir calidad de pantalla o suspender vídeo. |
| Colas acotadas y descarte por plazo | Evita que una sobrecarga temporal se convierta en segundos de retraso. | Debe respetar las dependencias de cuadros de vídeo. |

### 7.3. Jitter buffer adaptativo y reproducción

El jitter es la variación de los tiempos de llegada de paquetes. Si la voz se reprodujera al llegar cada paquete, cualquier fluctuación provocaría cortes o variaciones de ritmo. Se implementará un **jitter buffer adaptativo por pista**, basado en estrategias consolidadas como NetEq de WebRTC (referencia de diseño, no una capacidad que se presupone incluida en WebRTC.rs).

El receptor ordenará paquetes mediante números de secuencia y marcas temporales RTP, descartará duplicados y paquetes demasiado antiguos y estimará una profundidad objetivo con estadísticas de llegada recientes. Como punto inicial se utilizará un objetivo de 40 ms, con rango orientativo de 20–120 ms y adaptación rápida al alza cuando aumenta el jitter y gradual a la baja al estabilizarse. El límite se refiere al buffer de reproducción y no al retardo total.

Para reportar jitter se utilizará el estimador suavizado de RTP, definido en [RFC 3550, sección 6.4.1](https://www.rfc-editor.org/rfc/rfc3550.html#section-6.4.1):

$$
D_i=(R_i-R_{i-1})-(S_i-S_{i-1}),\qquad
J_i=J_{i-1}+\frac{|D_i|-J_{i-1}}{16}
$$

Aquí R es la llegada y S la marca temporal RTP, ambos expresados en las mismas unidades de reloj. Esta estimación es útil para telemetría, pero la profundidad objetivo incorporará información sobre la distribución de retardos tardíos, ocupación y pérdidas; no se fijará simplemente como un múltiplo del jitter medio.

Se compensará la deriva entre los relojes del micrófono y del dispositivo de salida mediante remuestreo adaptativo o ajuste suave del tiempo de reproducción. El cambio de duración preservando aproximadamente el tono, como WSOLA (Waveform Similarity Overlap-Add), permite ajustar la ocupación del buffer evitando saltos bruscos. Se preferirán implementaciones existentes, incluyendo una integración compatible de NetEq si se dispone de ella; de lo contrario, se integrarán los mecanismos equivalentes en el motor de audio.

### 7.4. Recuperación de pérdidas de audio

Opus proporciona mecanismos conocidos que se utilizarán con las opciones correspondientes del codificador y decodificador:

- **PLC (Packet Loss Concealment):** si no llega a tiempo una trama, el decodificador genera una aproximación del audio a partir de su estado previo, evitando un corte abrupto. No recupera exactamente el contenido original.
- **In-band FEC:** en modos compatibles, Opus puede incorporar información redundante de la trama anterior en el siguiente paquete. Se activará según pérdida observada, soporte negociado y presupuesto de bitrate; el receptor necesita disponer de ese paquete antes del plazo de reproducción. Puede exigir esperar una trama adicional y consume capacidad.
- **VBR (Variable Bitrate):** adapta la cantidad de bits a la complejidad del sonido y al presupuesto de tasa del controlador de congestión. Se usará el modo de voz adecuado para comunicación interactiva.
- **DTX (Discontinuous Transmission):** reduce la transmisión durante periodos sin voz, con ruido de confort o representación de silencio en el receptor. Será configurable y se favorecerá en situaciones de red limitada, ya que puede introducir transiciones menos naturales que la transmisión continua.

Para audio interactivo se priorizará la reproducción a tiempo con PLC/FEC sobre una retransmisión que llegaría después del plazo. Estos mecanismos no garantizan recuperar rachas largas de paquetes perdidos. Sus fundamentos están definidos en [RFC 6716](https://www.rfc-editor.org/rfc/rfc6716.html) y [RFC 7587](https://www.rfc-editor.org/rfc/rfc7587.html).

### 7.5. Procesamiento de voz

El procesamiento se realizará localmente, antes de codificar la voz, para evitar trabajo centralizado y enviar audio más limpio.

| Técnica | Decisión de implementación | Propósito |
|---|---|---|
| VAD (Voice Activity Detection) | Detector de actividad de voz con histéresis y tiempo de mantenimiento inicial de 150–300 ms. | Evita cambios rápidos del indicador de habla y cortes al final de palabras; permite alimentar DTX. |
| RNNoise | Red híbrida DSP/aprendizaje profundo, recurrente, mediante biblioteca existente. Activación configurable. | Reduce ruido ambiental, ventiladores y teclados sin transmitir el micrófono a servicios externos. |
| AEC (Acoustic Echo Cancellation) | Integración de un cancelador adaptativo existente, preferiblemente WebRTC Audio Processing / AEC3 cuando se pueda integrar. | Usa una referencia del audio efectivamente reproducido para estimar y sustraer el eco acústico. |
| AGC (Automatic Gain Control) | Ganancia suavizada con límites y limitador de picos. | Mantiene niveles de voz más uniformes sin amplificar ilimitadamente el ruido. |
| Remuestreo | Filtro polifásico bandlimitado o implementación de calidad equivalente, con estado por flujo. | Adapta frecuencias de muestreo y evita aliasing. |
| Mezcla y limitación | Mezcla PCM local en flotante, ganancia independiente por usuario y limitador de salida. | Preserva controles individuales y reduce clipping cuando hablan varias personas. |

Como orden inicial se utilizará cancelación de eco, reducción de ruido, ajuste de ganancia y detección de actividad; la referencia de reproducción deberá estar sincronizada con el audio de captura. Si se integra un procesador combinado, se respetará su pipeline interno y no se duplicarán etapas. Push-to-Talk y el mute manual tendrán precedencia sobre la detección automática. El usuario podrá desactivar DSP para reducir carga o evitar procesamiento innecesario con auriculares.

### 7.6. Estabilidad y latencia del vídeo

El vídeo se adaptará a la red y no al revés. La configuración inicial para pantalla compartida será 1080p/30 FPS, con 60 FPS y resoluciones superiores como opciones según capacidad. Se favorecerá el codificador por hardware en modo de baja latencia, evitando configuraciones de reordenación y buffering innecesario (por ejemplo, B-frames o lookahead prolongado cuando sea posible).

- **Adaptación de tasa y capas:** ajustar bitrate, resolución y frecuencia de cuadros según la estimación de red. Usar simulcast (RFC 8853) o codificación escalable cuando los códecs, cliente y SFU lo permitan. Un espectador lento podrá recibir una capa inferior sin forzar esa calidad a los demás. Simulcast aumenta codificación y tráfico de subida; se activará según necesidad, no por defecto para cada fuente.
- **Histéresis de calidad:** reducir calidad rápidamente al detectar congestión y aumentarla tras un periodo de estabilidad, evitando alternancias constantes de resolución.
- **NACK/RTX:** solicitar paquetes RTP faltantes y retransmitir solo si pueden llegar antes de su plazo y el presupuesto de congestión lo permite; RFC 4585 y RFC 4588.
- **PLI:** solicitar un nuevo cuadro de actualización cuando se pierde la capacidad de decodificar la secuencia, limitando la frecuencia de peticiones para evitar tormentas de keyframes.
- **Suscripción selectiva:** dejar de enviar vídeo a usuarios que no están viendo esa fuente, o seleccionar una capa de baja resolución para miniaturas visibles.
- **Sincronización de pistas:** utilizar marcas temporales RTP y correspondencias de reloj de RTCP para sincronizar imagen y audio de una misma captura.
- **Colas de captura con baja profundidad:** cuando el codificador se retrase, privilegiar cuadros recientes antes de codificar. Una vez codificado el vídeo se respetarán dependencias de cuadros y mecanismos de recuperación.

La reducción de bitrate no debe alterar la fluidez de la voz. Cuando no exista capacidad para ambos medios, se reducirá o pausará vídeo antes de sacrificar el presupuesto mínimo de audio.

### 7.7. Conectividad y reconexión

Se utilizará ICE con STUN y TURN para seleccionar una ruta viable. Trickle ICE permite intercambiar candidatos mientras se descubren, reduciendo esperas en el establecimiento. Se preferirá UDP cuando sea viable y se dispondrá de alternativas TURN negociadas para redes restrictivas. Ante un cambio de interfaz o una ruta que deje de funcionar, se intentará ICE restart antes de reconstruir completamente la sesión.

El cliente mantendrá estados explícitos de conexión (conectando, conectado, degradado, reconectando y desconectado), detectará fallos de señalización con ping/pong y conservará la sesión lógica cuando la conexión multimedia siga funcionando. Como valores iniciales, ping cada 20 s, timeout de 10 s por respuesta y reconexión inmediata en un cambio de red conocido. Se ajustarán los temporizadores a las restricciones de NAT y sesión.

Para evitar reintentos simultáneos entre numerosos clientes se utilizará **exponential backoff con full jitter**:

$$
t_n\sim U(0,\min(t_{max}, t_0\,2^n))
$$

Se propone t₀ = 500 ms y t_max = 30 s. El contador se reinicia después de recuperar una conexión estable; los errores permanentes de autorización no se reintentan indefinidamente. Las cifras son valores iniciales ajustables, no una propiedad del algoritmo.

### 7.8. Concurrencia, memoria y latencia interna

El diseño aplicará directamente patrones habituales de software de tiempo real:

- Colas SPSC y ring buffers preasignados para intercambio de audio entre productor y consumidor; no usar mutex contenciosos ni realizar operaciones de disco, red o logging en los callbacks de audio.
- Separar las tareas de audio sensibles a plazos de las tareas asíncronas de red y de la interfaz. El trabajo intensivo de DSP y codificación no bloqueará el executor de Tokio.
- Compartir buffers inmutables o usar pools de memoria en el plano multimedia para evitar copias por suscriptor cuando resulte posible; la protección SRTP por sesión puede seguir requiriendo trabajo individual.
- Backpressure y colas acotadas para cada conexión. Coalescer actualizaciones efímeras de presencia; no descartar silenciosamente mensajes persistentes: recuperarlos mediante cursor y resincronización.
- Renderizado por eventos, virtualización del historial, procesamiento de imágenes fuera de la UI y suspensión de animaciones no visibles.
- Captura y codificación de vídeo en GPU cuando sea viable, evitando lecturas completas de texturas a CPU. Ajustar FPS/bitrate si la codificación compite con el juego.

La arquitectura de voz y vídeo separará captura, transporte y reproducción, evitando colas sin límites y serialización Protobuf de paquetes RTP. El presupuesto de latencia extremo a extremo se descompone en captura/paquetización, DSP y codificación, tránsito (incluida la SFU), jitter buffer, decodificación y reproducción. No todas las etapas dependen del software ni todas pueden minimizarse simultáneamente.

### 7.9. Qué se adopta y qué se verifica

No se planteará una investigación para decidir si los estándares RTP/RTCP, la SFU, Opus, el control de congestión, la recuperación de pérdidas o el jitter buffer son útiles: son mecanismos establecidos y forman parte de la arquitectura. La validación del proyecto se limitará a confirmar que las bibliotecas elegidas los implementan correctamente o permiten integrarlos, que operan juntos y que los parámetros seleccionados satisfacen los presupuestos de la sección 10.

Los valores exactos de retardo, bitrate, ocupación, consumo de RAM y FPS dependen de red, dispositivos y hardware. Se medirán como criterios de aceptación y regresión, no como requisito para reconsiderar cada algoritmo consolidado.

Como presupuesto ilustrativo para la meta de voz inferior a 150 ms, se asignan 20 ms a captura y paquetización, 10 ms a DSP y codificación, 50 ms a tránsito y SFU, 40 ms al jitter buffer y 15 ms a decodificación/salida: 135 ms en total. Es un ejemplo de planificación, no una medición; los términos deben instrumentarse sin contabilizar dos veces el mismo buffering. Si la red tiene mayor retardo, el presupuesto deberá cambiar o la meta no será alcanzable.

Las pruebas de aceptación se ejecutarán con escenarios controlados de latencia, jitter, pérdida aleatoria y pérdida en ráfagas, incluyendo un cambio súbito de capacidad y corte temporal de red. Los resultados relevantes son playout tardío, porcentaje de audio reconstruido, retardo p50/p95, recuperación de sesión y adaptación de vídeo. El objetivo es detectar regresiones e integraciones defectuosas, no volver a demostrar la teoría de cada técnica.


## 8. Protocolo y modelo de dominio

Las entidades centrales serán usuarios, sesiones, comunidades, membresías, roles, canales, mensajes, invitaciones y salas multimedia. Cada una tendrá identificadores estables. Los participantes y sus pistas multimedia se modelarán como recursos independientes, sin asumir un número fijo de integrantes.

### 8.1. Contratos Protobuf desde el inicio

Se utilizarán archivos .proto versionados (por ejemplo, paquete relay.v1), compartidos entre cliente y backend. Los tipos Rust se generarán con prost-build durante la compilación y se expondrán desde la biblioteca de protocolo. Se utilizará un mensaje envolvente con versión de protocolo, identificador de evento o petición, cursor cuando proceda y un campo oneof para distinguir los tipos de payload. Cada mensaje binario completo de WebSocket contendrá una envolvente Protobuf; no se añadirá un delimitador redundante cuando el transporte ya delimita los mensajes.

| Canal | Formato |
|---|---|
| REST de autenticación y administración | JSON |
| WebSocket de chat, presencia, eventos y comandos | Protobuf binario |
| Señalización WebRTC | Protobuf (con SDP e ICE incluidos como campos de señalización) |
| Audio y vídeo | RTP/SRTP; Opus y códec de vídeo negociado, sin envolvente Protobuf |
| RPC interno futuro | Protobuf mediante gRPC/tonic si se separan servicios |

Protobuf reduce la repetición de nombres de campos y permite código generado, pero no reemplaza la validación de negocio, el cifrado ni el transporte. La aplicación rechazará mensajes demasiado grandes, malformados o con operaciones inválidas.

Las reglas de evolución incluyen no renumerar ni reutilizar campos, reservar números y nombres eliminados, agregar campos compatibles y verificar cambios incompatibles mediante una herramienta de análisis de esquemas (por ejemplo, Buf). Se negociará la versión mayor compatible en el establecimiento de sesión, y los clientes manejarán eventos desconocidos sin cerrar la conexión innecesariamente. La eficiencia de serialización es una ventaja adicional, no el principal ahorro de ancho de banda comparado con el vídeo.

### 8.2. Eventos y consistencia

El protocolo de eventos incluirá una versión, tipo de evento, identificador y payload tipado. Las operaciones sensibles se validarán mediante políticas de autorización. Se contemplarán eventos como:

| Evento | Propósito |
|---|---|
| `message.created` | Distribuir un mensaje aceptado y persistido. |
| `presence.updated` | Actualizar el estado de un usuario. |
| `voice.participant.joined` | Informar de un ingreso a sala. |
| `voice.participant.left` | Informar de una salida o desconexión. |
| `media.track.published` | Notificar la disponibilidad de una pista multimedia. |
| `media.track.unpublished` | Retirar una pista multimedia. |

Los nombres son ilustrativos y se formalizarán en una especificación separada. El protocolo debe admitir evolución compatible, mensajes repetidos y clientes que se reconecten después de una interrupción.

Los comandos de creación de mensajes utilizarán identificadores de idempotencia asociados al usuario, con restricción única y respuesta consistente ante reintentos. Los eventos persistentes utilizarán cursores por flujo o canal, con orden establecido por el servidor y recuperación desde el último cursor confirmado; los eventos efímeros podrán reemplazarse por el estado más reciente. Las escrituras y la publicación fiable se coordinarán mediante una transacción y, si existe envío asíncrono, un patrón transactional outbox para evitar pérdida de eventos entre persistencia y notificación.

## 9. Seguridad y privacidad

- La instancia puede habilitar el registro con una identidad federada verificada. El registro y el acceso a comunidades son operaciones independientes. Las comunidades privadas conservan el acceso por invitación y los permisos se verifican en el servidor para cada comunidad y canal.
- Contraseñas protegidas con un algoritmo moderno de derivación como Argon2id, o un mecanismo de identidad equivalente debidamente validado.
- Sesiones revocables, expiración de credenciales y almacenamiento seguro de tokens en el cliente.
- TLS para la API y WebSocket; DTLS-SRTP para los medios WebRTC.
- Credenciales temporales para TURN y autorización de acceso a sesiones multimedia.
- Límites de tamaño, frecuencia de peticiones y conexiones; validación de los datos recibidos y protección frente a abuso.
- Registros estructurados sin contraseñas, tokens, contenido privado ni audio.
- Copias de seguridad y restauración verificadas para la información persistente.

El cifrado WebRTC protege el transporte entre clientes y la SFU; no implica por sí solo cifrado de extremo a extremo entre todos los participantes. Se prevé E2EE multimedia mediante SFrame (RFC 9605) como ampliación futura; el modelo de confianza, las fronteras de integración y la gestión de claves se especifican en la sección 14.6. El E2EE de mensajes se tratará por separado.

## 10. Rendimiento y criterios de aceptación

El objetivo es que Relay pueda permanecer abierto durante partidas sin afectar perceptiblemente su rendimiento. Se proponen las siguientes metas de referencia, no garantías obtenidas de benchmarks:

| Métrica | Meta inicial |
|---|---|
| RAM del cliente en reposo | Hasta 100 MB. |
| RAM del cliente en llamada de voz | Hasta 150 MB en una sala pequeña de referencia. |
| CPU promedio del cliente en llamada de voz | Hasta 2 % de la CPU total del equipo de referencia. |
| GPU del cliente en reposo o minimizado | Sin renderizado continuo innecesario; uso cercano al reposo. |
| Latencia de voz extremo a extremo | Mediana inferior a 150 ms en una red de referencia favorable; registrar también p95. |
| Inicio del cliente | Aproximadamente 1 s hasta una interfaz interactiva en el equipo de referencia. |
| Calidad en condiciones adversas | Mantener audio inteligible y recuperarse de pérdida, jitter y cortes medidos. |

Las mediciones se realizarán en compilaciones release y con un entorno documentado, incluyendo hardware, sistema operativo, versión de dependencias, duración de la prueba, red y número de participantes. Se incluirá memoria del proceso y sus auxiliares, carga CPU/GPU, uso de red, latencia, pérdidas de paquetes y FPS/frametime de videojuegos con y sin llamada.

Se probará con 2, 5, 10 y 20 participantes simulados o reales, sin afirmar que esos tamaños estén soportados hasta validar las pruebas. También se comprobarán reconexiones, cambios de dispositivo, aislamiento de salas y sesiones prolongadas.

Como aproximación, para una sala de N participantes que publican voz al mismo bitrate b, si todos reciben todas las pistas, el tráfico saliente de la SFU es N × (N − 1) × b, sin incluir sobrecarga. Para una sola pantalla compartida a bitrate v y k espectadores, es k × v. El control de suscripciones, bitrate adaptativo y detección de silencio ayudará a evitar tráfico innecesario.

## 11. Organización del código

El proyecto se organizará como un repositorio único con un Cargo Workspace. La estructura siguiente es un ejemplo orientativo, no una organización obligatoria de rutas ni archivos. El agente podrá adaptarla a las responsabilidades reales, preservando las fronteras de arquitectura y evitando crear bibliotecas vacías únicamente para cumplir una plantilla.

```text
relay/
├── apps/
│   ├── desktop/
│   ├── server/
│   └── media-server/
├── crates/
│   ├── domain/
│   ├── protocol/
│   ├── client-sdk/
│   ├── persistence/
│   ├── audio-engine/
│   └── video-engine/
├── migrations/
├── tests/
├── benchmarks/
├── docs/
├── Cargo.toml
├── AGENTS.md
└── README.md
```

El dominio contendrá las reglas de negocio; el protocolo definirá contratos compartidos; el SDK gestionará las conexiones y el estado remoto; los motores multimedia encapsularán la captura, el procesamiento y la reproducción. Los ejecutables se ocuparán de componer las dependencias y arrancar sus respectivos servicios.

Se aplicarán principios de Clean Code, nombres descriptivos, errores tipados en las fronteras de módulos, uso limitado de código unsafe, dependencias justificadas y comentarios en inglés únicamente cuando aporten contexto no evidente. Se utilizarán rustfmt, Clippy, pruebas unitarias, pruebas de integración y benchmarks reproducibles. Las versiones y licencias de dependencias serán revisadas antes de distribuir el cliente.

## 12. Plan de implementación

| Fase | Trabajo principal | Resultado verificable |
|---|---|---|
| 0. Integración multimedia inicial | Consolidar contratos Protobuf, integrar WebRTC/SFU, CPAL y Opus; identificar soporte efectivo de GCC, ICE/TURN y recuperación de pérdidas. | Tres o más clientes intercambian voz y se identifican las integraciones pendientes, sin repetir pruebas de eficacia de algoritmos establecidos. |
| 1. Fundamentos | Workspace, modelos de dominio, protocolo, PostgreSQL, migraciones, autenticación e invitaciones. | Creación de usuarios y comunidades, permisos y sesiones comprobados. |
| 2. Comunicación textual | Canales, mensajes persistentes, WebSocket, historial y presencia. | Los clientes intercambian mensajes y recuperan el historial tras reconectarse. |
| 3. Motor de voz grupal | SFU, señalización, autorización, GCC, pacing, jitter buffer adaptativo, PLC/FEC, DSP, control individual y métricas. | Llamadas grupales con ingreso y salida dinámica; recuperación de cortes y pruebas de carga. |
| 4. Escritorio utilizable | Iced, SQLite local, ajustes, dispositivos, Push-to-Talk, mute, bandeja, diagnóstico básico y reconexión. | Un grupo privado puede usar texto y voz regularmente, incluyendo fallos comunes de red/dispositivo. |
| 5. Vídeo y pantalla | Captura y codificación por hardware, audio por proceso, recuperación de pérdidas, perfiles de contenido, adaptación y límites de recursos. | Captura con fuente/calidad configurable, degradación controlada y métricas de rendimiento bajo carga. |
| 5.1. Federated identity and external accounts | Passwordless registration, provider sign-in, account linking, and optional profile import. The operator can enable open federated registration. | Discord, Google, Steam, and configured OpenID Connect providers resolve to independent Relay accounts and revocable Relay sessions. See the [federated identity guide](docs/federated-identity.md). |
| 6. Estabilización | Seguridad, backups, empaquetado, firma de artefactos, actualizaciones, profiling, accesibilidad, diagnóstico y pruebas prolongadas. | Primera versión estable, medible, distribuible y reproducible. |
| 7. Evolución | E2EE, modo gaming avanzado, plataformas adicionales y escalado según demanda. | Ampliaciones compatibles con los límites existentes y con criterios de aceptación propios. |

Las fases son incrementales. El primer trabajo técnico será integrar el camino multimedia grupal, que concentra las principales dependencias de implementación. Se construirá sobre algoritmos consolidados y se verificará su integración mediante criterios de aceptación concretos, antes de dedicar tiempo a una interfaz completa.

## 13. Evolución y escalabilidad

Inicialmente todos los componentes funcionarán en una sola instancia lógica de cada servicio. El objetivo es conservar la posibilidad de separar el servidor multimedia del backend, agregar nodos y trasladar la base de datos sin cambiar las interfaces públicas.

Al aumentar la demanda, el backend podrá asignar salas nuevas a nodos disponibles según carga, capacidad y región de red. Cada sala conservará afinidad con el nodo que la mantiene. La distribución de sesiones existentes requerirá mecanismos específicos de reconexión o migración; no se asumirá que un balanceador de red puede mover automáticamente una llamada activa.

Cuando existan varios servidores principales, habrá que compartir presencia, eventos, sesiones y coordinación de sala según las necesidades observadas. Se incorporarán mecanismos de mensajería o caché distribuida solo entonces. No se diseñará para un límite artificial de dos usuarios, pero tampoco se prometerá una capacidad de cientos sin mediciones.

## 14. Requisitos adicionales de ingeniería y experiencia de escritorio

Los requisitos siguientes complementan las secciones anteriores. Las estrategias marcadas como preferidas constituyen referencias para el agente, no una obligación de replicar una estructura concreta de código.

### 14.1. Arquitectura concurrente y ciclo de vida

**Decisión:** iniciar con un proceso de escritorio y subsistemas independientes. No adoptar una arquitectura multiproceso simplemente para separar responsabilidades; considerar aislamiento adicional si existe una necesidad real de tolerancia a fallos o seguridad.

| Subsistema | Responsabilidad y restricciones |
|---|---|
| UI | Hilo principal de Iced, presentación y estado observable. No ejecutar I/O ni trabajo costoso en manejadores de interacción. |
| Runtime de red | Tokio: conexiones, autenticación, eventos, temporizadores, señalización. No bloquear el executor con DSP o codificación. |
| Motor de voz | Captura, procesamiento, mezcla y reproducción con plazos estrictos. No esperar disco, interfaz, red, logs o locks contenciosos en callbacks de audio. |
| Motor de vídeo | Captura, codificación, recepción y presentación, con límites independientes de colas, suscripciones y trabajo. |
| Estado local | SQLite, preferencias, caché y sincronización fuera del hilo de UI. |

Se preferirán mensajes internos tipados, canales acotados, ring buffers SPSC preasignados para audio, reutilización de buffers y backpressure. La implementación puede elegir las primitivas concretas de Tokio y Rust, así como la organización de tareas e hilos. No se requiere un hilo por módulo. El trabajo intensivo deberá mantenerse fuera de los bucles sensibles a latencia.

Cada subsistema tendrá un propietario claro de recursos, cancelación, manejo de errores y limpieza determinista de dispositivos, sockets, timers y tareas. Se usarán máquinas de estado explícitas para conexión, llamada, captura y sincronización. Se recomienda concurrencia estructurada o supervisión de tareas; CancellationToken de tokio-util es una alternativa, no un requisito.

**Comportamientos obligatorios:** la voz debe continuar durante una navegación lenta o una consulta fallida; minimizar la ventana no interrumpe la llamada; perder temporalmente señalización no obliga a cerrar medios que todavía funcionan. Cerrar definitivamente debe detener capturas y liberar recursos con plazo acotado; el cierre anormal debe permitir recuperar estado persistente al reiniciar. Un único proceso no garantiza sobrevivir a un fallo fatal del mismo.

### 14.2. Compatibilidad con videojuegos y recursos del equipo

Relay utilizará APIs soportadas por el sistema operativo para audio, captura, atajos, bandeja y notificaciones. No inyectará DLL en juegos, no modificará memoria de otros procesos ni intentará eludir protecciones antitrampas. El overlay inyectado queda fuera del alcance inicial; un modo compacto externo es preferible.

Push-to-Talk deberá funcionar mientras el juego tenga foco, sin almacenar ni procesar entradas de teclado ajenas al atajo configurado. Deberá liberar el micrófono ante desconexión, pérdida del estado del atajo o cambio de sesión. Los atajos no deben interferir innecesariamente con otras aplicaciones. La compatibilidad con antitrampas no puede garantizarse para todos los juegos.

El motor de voz tendrá prioridad sobre procesamiento de vídeo y trabajo visual. Si se utilizan prioridades de hilo, se recurrirá a mecanismos documentados para multimedia y no a incrementar indiscriminadamente la prioridad de toda la aplicación. El renderizado será bajo demanda, se virtualizarán listados y se reducirán animaciones, miniaturas y trabajos de fondo cuando no sean visibles.

#### Administrador adaptativo de recursos

El cliente tendrá una política de rendimiento independiente de la UI, inicialmente basada en reglas sencillas. Deberá coordinar disponibilidad de CPU, GPU, memoria, cola de cuadros y presupuesto de red, sin competir con el controlador de congestión.

- Medir señales reales: tiempo de captura/codificación, frames descartados, profundidad de colas, callbacks de audio incumplidos, uso de motor gráfico/vídeo y presión de memoria.
- Mantener un muestreo acotado. Usar EWMA, histéresis y tiempos de permanencia como enfoques preferidos para evitar cambios de calidad ante picos aislados.
- Priorizar, en este orden: voz y control esencial de sesión; chat interactivo; vídeo/pantalla; tareas decorativas, precargas y trabajo de fondo.
- Ante sobrecarga local, reducir trabajo visual no esencial y luego calidad de vídeo. Ante congestión de red, respetar la tasa indicada por el controlador GCC y reducir o pausar vídeo antes de sacrificar el presupuesto mínimo de voz.
- Recuperar calidad de forma gradual tras estabilidad sostenida, sin oscilaciones y sin sobrepasar el presupuesto de red.

Se ofrecerán modos equilibrado y gaming/ahorro, y control manual de calidad dentro de límites efectivos del hardware durante la fase de vídeo. El modo gaming automático avanzado puede desarrollarse después de validar el núcleo, pero las fronteras del motor deben permitir reducir carga visual desde el inicio. No requiere IA ni detectar juegos mediante acceso a su memoria.

### 14.3. Gestión de dispositivos y rutas de audio

CPAL será la abstracción principal de audio. Si no cubre una necesidad nativa de Windows, usar windows-rs y WASAPI/Core Audio. Se preferirá el modo compartido para convivir con juegos y otros programas. Notificaciones como IMMNotificationClient e IAudioSessionEvents permiten reaccionar a cambios de dispositivos o sesión; el agente puede usar una abstracción equivalente que garantice estos comportamientos.

| Situación | Resultado requerido |
|---|---|
| Cambio de dispositivo predeterminado | Si se eligió modo automático, reabrir la ruta apropiada; si se eligió dispositivo manualmente, mantenerlo mientras exista. |
| Desconexión de micrófono | Detener transmisión, informar del problema y restaurar únicamente una entrada autorizada. No activar silenciosamente otra fuente privada. |
| Desconexión de auriculares | Aplicar la política de salida configurada; no pasar inesperadamente a altavoces públicos si el usuario requiere privacidad. |
| Cambio de formato o sample rate | Reconfigurar y remuestrear sin reconectar toda la sala; evitar clicks innecesarios. |
| Bluetooth | Adaptarse a perfiles y formatos disponibles; avisar si el micrófono reduce calidad de reproducción. |
| Suspensión y reanudación | Recrear recursos inválidos, recuperar conexiones y preservar mute/deafen. No iniciar captura sin intención válida. |
| Saturación o ausencia de señal | Mostrar nivel de entrada y errores accionables; permitir prueba de micrófono y control de ganancia. |
| Fallo de un dispositivo | Aislar el fallo, limitar reintentos y ofrecer selección de otra fuente o salida. |

La selección debe ser idempotente y tolerar notificaciones fuera de orden. La prueba del dispositivo se realizará localmente. Se requiere mute, deafen, volumen por participante, selección independiente de entrada/salida y niveles visibles.

**Separación de audio:** las pistas de micrófono y sonido del videojuego serán independientes, con perfiles, mute y niveles distintos. RNNoise, VAD, AEC y AGC de voz no se aplicarán automáticamente al audio compartido de un juego. Se evitará realimentación al compartir sonido del sistema, preferiblemente capturando únicamente el proceso seleccionado o excluyendo el propio audio que Relay reproduce cuando la API lo permita.

### 14.4. Captura de pantalla y audio de aplicación

**Decisión preferida para Windows:** Windows Graphics Capture para pantalla/ventana; WASAPI loopback para audio general y captura por proceso cuando esté soportada; integración nativa mediante windows-rs o bibliotecas equivalentes. El usuario elegirá explícitamente la fuente y si incluye audio. La interfaz mostrará un indicador de captura activa y permitirá detenerla inmediatamente.

Ruta conceptual de baja latencia:

1. Capturar la superficie como textura GPU.
2. Convertir al formato de entrada del codificador, preferiblemente sin descargar cuadros completos a CPU.
3. Codificar con aceleración de hardware y ajustes de baja latencia.
4. Empaquetar frames en RTP y transmitir a la SFU.
5. Recibir, decodificar y presentar, aprovechando hardware cuando sea viable.

Se busca minimizar transferencias GPU–CPU y copias entre etapas; zero-copy literal no es condición universal si el hardware, driver o API requiere copias. El agente podrá seleccionar los bindings, APIs de captura, tipos de texturas y codificadores adecuados. Los backends deberán aprovechar NVENC, Intel Quick Sync y AMD AMF cuando sean compatibles; también se permite usar aceleración del sistema operativo que seleccione internamente hardware adecuado. No se construirán codificadores propios.

Se ofrecerá fallback por software con límites de calidad/carga, o un mensaje claro de incompatibilidad. El códec inicial será H.264, VP8 como alternativa y AV1 como expansión negociada según soporte, eficiencia y licencias. No transmitir códecs que el receptor no pueda decodificar.

La captura debe gestionar cambios de resolución, cierre de ventana, cambio de monitor, pérdida de dispositivo gráfico y suspensión. No intentar acceder a superficies o contenidos que el sistema deniegue. Ante fallo, detener captura de forma segura, liberar recursos y mostrar su estado. Sincronizar audio y vídeo mediante marcas temporales y correspondencias RTP/RTCP.

#### Perfiles de contenido

| Perfil | Configuración inicial orientativa | Política de calidad |
|---|---|---|
| Documentos/escritorio | 1080p, 15 FPS, 1–3 Mbps | Priorizar legibilidad; reducir cuadros innecesarios en contenido estático. |
| Videojuegos | 1080p, 60 FPS, 6–10 Mbps | Priorizar movimiento, baja latencia y rendimiento del juego. |
| Vídeo audiovisual | 1080p, 30 FPS, 4–6 Mbps | Equilibrar calidad y sincronización audiovisual. |
| Ahorro | 720p, 15–30 FPS, 1–2,5 Mbps | Reducir carga de codificación y uso de red. |
| Personalizado | Resolución, FPS y bitrate dentro de capacidades | Respetar límites de recursos, red y receptor. |

Los valores no garantizan calidad para todos los contenidos. Una primera ruta 1080p/30 FPS es suficiente para entregar pantalla compartida; las opciones superiores se habilitarán conforme exista soporte. Si hay congestión, se degradará calidad manteniendo voz. Simulcast o SVC se emplearán cuando beneficien a espectadores con capacidades diferentes, sin obligar a codificar varias capas para toda fuente.

### 14.5. Persistencia local y sincronización

**Decisión:** PostgreSQL es fuente de verdad del servidor; SQLite es la base local del cliente para caché, preferencias estructuradas e información pendiente. Se recomienda usar WAL, transacciones breves y migraciones versionadas cuando resulte apropiado.

La aplicación debe abrir y mostrar el historial reciente cacheado aunque el servidor no esté disponible, indicando expresamente que los datos pueden estar desactualizados. No prometer audio offline ni habilitar acciones protegidas a partir de permisos locales obsoletos.

- Cargar de forma rápida comunidades, canales, historial reciente y preferencias desde el almacenamiento local, sin bloquear el renderizado esperando la red.
- Implementar envío optimista: mensaje pendiente, confirmado o fallido. La confirmación proviene del servidor. Guardar operaciones pendientes de forma durable con identificadores de idempotencia, reintentos acotados y opción de gestionar errores.
- Recuperar cambios mediante cursores de sincronización; solicitar una instantánea si el cursor ha expirado o existe un hueco no recuperable. Deduplicar eventos, reconciliar ediciones/eliminaciones y operaciones de múltiples dispositivos conforme al orden autorizado por el servidor.
- La caché tendrá límites de tamaño, retención, antigüedad y cuotas configurables; no expulsar automáticamente operaciones pendientes. Las imágenes y archivos tendrán políticas independientes.
- La transferencia de adjuntos no se realizará como payload binario grande dentro del WebSocket de eventos; se utilizará una ruta de transferencia autorizada con límites y verificación de tamaño/integridad.
- Aislar los datos locales por cuenta y servidor. Al revocar acceso, reconciliar el estado y aplicar la política de eliminación de datos correspondientes en la siguiente conexión; no se presume revocación remota de información ya descargada.
- No guardar tokens, claves o contraseñas en SQLite como texto plano. Utilizar almacenes de credenciales del sistema operativo. El cierre de sesión revocará o eliminará credenciales y ofrecerá limpiar datos privados.

La escritura optimista y la cola local no modifican la autoridad del servidor. El usuario no debe ver como entregado un mensaje que todavía está pendiente.

### 14.6. Privacidad y cifrado de extremo a extremo

**MVP:** TLS/WSS y DTLS-SRTP son obligatorios. El modelo de confianza admite que la administración del servidor tiene acceso técnico a datos almacenados y medios terminados en la SFU. No se anunciará E2EE mientras solo exista protección de transporte.

El acceso al plano de control y multimedia estará vinculado a la misma identidad y autorización. La expulsión de un usuario o revocación de permisos debe detener sus publicaciones y suscripciones; las credenciales de medios/TURN tendrán alcance y expiración. Aplicar cuotas por usuario, sala y conexión, y evitar que consumidores lentos afecten al resto.

No se grabarán ni se enviarán medios a terceros por defecto. Captura de micrófono, cámara, pantalla y audio requiere acción/consentimiento válido e indicador de actividad. Se minimizará telemetría y no se incluirá audio, mensajes, contraseñas, tokens ni claves en logs o diagnósticos exportados.

**Futuro: E2EE multimedia.** Adoptar SFrame (RFC 9605) como estándar preferido para cifrar contenido audiovisual entre participantes sin impedir el enrutamiento de la SFU. Preservar una frontera entre codificación y empaquetado RTP, y entre desempaquetado y decodificación, que permita integrar protección de frames posteriormente. No implementar un mecanismo de cifrado propietario.

SFrame no resuelve gestión de claves. La futura especificación debe contemplar identidad de dispositivos, autenticidad de participantes, establecimiento, rotación y revocación de claves cuando cambien miembros, recuperación y seguridad ante repetición. Seleccionar un protocolo o biblioteca mantenidos antes de activar E2EE. No enviar claves de contenido al servidor que no deba descifrarlas.

El E2EE de mensajes es una decisión distinta, con consecuencias sobre búsqueda, historial, sincronización multidispositivo, recuperación de cuenta y moderación. No se considera obligatorio para el MVP; debe diseñarse explícitamente, no mediante una bandera que aparente cifrado.

### 14.7. Observabilidad y diagnóstico accesible

El cliente tendrá una vista de diagnóstico que permita comprender el problema sin interrumpir una llamada. Se mostrarán indicadores de conexión resumidos y datos técnicos accesibles bajo demanda. Las métricas avanzadas estarán disponibles progresivamente a medida que el stack las exponga.

| Categoría | Métricas objetivo |
|---|---|
| Red | RTT, jitter, pérdida, bitrate entrante/saliente, estimación de ancho de banda y ruta ICE (directa a SFU o TURN). |
| Audio | Jitter buffer objetivo y actual, tramas ocultadas o recuperadas, underruns/overruns, niveles y dispositivo activo. |
| Vídeo | Códec, resolución, FPS, bitrate, tiempo de codificación, frames descartados, retransmisiones y aceleración efectiva. |
| Cliente | CPU, RAM, actividad de renderizado, colas, latencia de comandos, reconexiones y fallos por subsistema. |
| SFU | Participantes/pistas, bitrate por sala/nodo, pérdida, feedback RTP, profundidad de colas y capacidad utilizada. |

Se debe distinguir RTT de latencia de voz extremo a extremo y valores medidos de estimados/no disponibles. Preferir ventanas móviles y muestreo limitado; las métricas no deben convertirse en una carga relevante. Usar Tracing y eventos correlacionables con sesiones sin exponer identificadores privados innecesarios.

El usuario deberá recibir errores accionables: red degradada, dispositivo desconectado, codificador sobrecargado, credenciales vencidas o incompatibilidad. Exportación de diagnóstico voluntaria y saneada. No activar telemetría externa obligatoria.

### 14.8. Pruebas y validación de integración

La calidad se evaluará en capas: pruebas unitarias de dominio y máquinas de estados, integración de contratos y persistencia, pruebas end-to-end con clientes sintéticos y reales, simulación de redes, rendimiento y estabilidad prolongada. Se usarán compilaciones release para benchmarks.

| Herramienta sugerida | Propósito |
|---|---|
| cargo test, rustfmt y Clippy | Pruebas y calidad básica del workspace; obligatorias. |
| proptest | Propiedades de contratos, comandos, serialización y estados. |
| cargo-fuzz | Robustez de parsers y entradas de red, así como fronteras nativas relevantes. |
| loom | Explorar interacciones concurrentes en modelos acotados compatibles con sus primitivas. |
| Criterion | Microbenchmarks de rutas sensibles, cuando se necesiten. |
| tc netem o proxy equivalente | Latencia, jitter, reordenamiento, pérdida aleatoria y en ráfagas, ancho de banda y cortes. |
| Testcontainers o entorno equivalente | Base PostgreSQL desechable, migraciones e integración de servicios. |
| Tracy, flamegraphs o profiler del sistema | CPU, memoria, hilos y plazos multimedia. |
| Clientes sintéticos | Varias salas y participantes, tráfico, desconexiones y carga SFU sin requerir muchos equipos físicos. |

Estas herramientas son ejemplos; el agente elegirá equivalentes adecuados y no necesita incorporarlas todas. La CI ejecutará comprobaciones rápidas por cambio; carga, sesiones prolongadas y fuzzing extendido podrán ejecutarse periódicamente. Los algoritmos consolidados no requieren revalidación teórica; se comprueban sus contratos, integración y regresiones.

| Escenario mínimo | Criterio de aceptación |
|---|---|
| 3 o más usuarios en una sala | Voz grupal, volumen individual, suscripciones y aislamiento de comunidades/canales correctos. |
| Corte de red de 30 segundos | Recuperación automática cuando vuelva la conexión y las credenciales sean válidas; no duplicar mensajes ni bloquear UI. |
| Congestión y pérdida en ráfagas | Degradación controlada del vídeo; voz inteligible dentro de condiciones de red objetivo; descartar medios vencidos. |
| Cambio de dispositivo, suspensión/reanudación | Restaurar recursos y estado o pedir una acción clara; no transmitir inesperadamente. |
| Reinicio de un servicio | Reintentos acotados, reconstitución de sesión y estado; evitar participantes fantasma o duplicados. |
| Revocación durante llamada | Denegar operaciones y retirar acceso multimedia. |
| Clientes con versiones distintas y compatibles | Correcto manejo de campos y eventos nuevos; rechazo explícito de una versión incompatible. |
| Mensajes malformados y consumidores lentos | Sin panic, agotamiento no acotado ni bloqueo de otros clientes; validación y límites aplicados. |
| Sesión de 24 horas, prueba prolongada | Sin crecimiento sostenido injustificado de memoria, tareas, descriptores o colas. |
| Juego bajo carga, voz y captura | Prioridad de voz; reducción de calidad de vídeo cuando haya sobrecarga; métricas verificables. |
| Reinicio del cliente estando offline | Caché visible como local y operaciones pendientes durables; reconciliación sin duplicados. |

#### Rendimiento en videojuegos

Comparar juego solo, juego con Relay en reposo, llamada de voz grupal y pantalla compartida, incluyendo ventana minimizada y mismos parámetros del juego. Registrar CPU, RAM residente, GPU por motor, FPS promedio, 1% lows, frametime y salud de audio. Como meta de referencia inicial se busca una reducción de FPS promedio no mayor al 5 % durante una llamada de voz en el equipo de prueba; registrar frametime y 1% lows por separado. No se fija un porcentaje universal para pantalla compartida: depende de GPU, carga y codificador. Es un objetivo propuesto, no evidencia obtenida.

### 14.9. Empaquetado, distribución y actualizaciones

Para la primera versión estable se requiere un instalador Windows, generación reproducible de artefactos en CI en la medida posible y actualización autenticada. El formato de instalador (MSI, EXE u otro adecuado) queda a criterio del agente.

- Generar artefactos release a partir de versiones identificables, con checksum y firma digital verificable; firmar binarios e instaladores con mecanismos del sistema cuando existan certificados apropiados. Una firma no garantiza por sí sola reputación SmartScreen.
- Verificar versión y firma del manifiesto/paquete antes de instalarlo, además de HTTPS. Mantener las claves de firma separadas de credenciales normales del backend; no distribuir claves privadas.
- Usar canales estable y experimental y versionado semántico de artefactos, independientemente de la versión mayor del protocolo.
- Nunca reiniciar silenciosamente durante una llamada; programar o solicitar actualización. Las descargas de fondo deben respetar presupuestos de recursos.
- Aplicar actualizaciones de forma recuperable ante interrupciones. Permitir rollback compatible con el esquema de datos o disponer de una estrategia de recuperación segura; no asumir que cualquier versión antigua puede abrir datos migrados.
- Publicar changelog y licencias de terceros. Fijar dependencias reproduciblemente; usar cargo-audit y cargo-deny o equivalentes para vulnerabilidades, licencias y políticas, con excepciones justificadas.

No se fija ningún proveedor, URL de despliegue ni herramienta de publicación. Estos aspectos podrán definirse posteriormente sin acoplar el cliente a una infraestructura concreta.

### 14.10. Reutilización de motores y bibliotecas maduras

El agente debe priorizar librerías consolidadas antes de reescribir componentes multimedia. WebRTC.rs es el punto de partida del transporte/SFU, str0m la alternativa prevista. Se priorizarán Opus, RNNoise y procesamiento de audio existente, incluidos módulos de libwebrtc cuando resulte viable. No se da por sentado que WebRTC.rs o str0m proporcionen todo el procesamiento multimedia que incluye una implementación completa de WebRTC.

Se permite reutilizar bibliotecas C/C++ y bindings para DSP, captura, códecs y aceleración cuando ofrezcan mejor madurez. La integración debe encapsular FFI con invariantes claras de memoria, hilos, propiedad de recursos y callbacks; limitar unsafe a fronteras justificadas. Evitar propagar los tipos de implementación por todo el dominio. No asumir que un SDK ligado a un servidor específico es compatible con una SFU propia.

Los contratos de cada subsistema describirán datos, errores y ciclo de vida, no la estructura concreta de clases. Las decisiones de dependencias críticas, licencias y limitaciones se registrarán en ADR cuando cambien el diseño. La pureza del lenguaje no es más importante que la calidad y madurez del producto.

### 14.11. Experiencia, accesibilidad y comportamiento de la interfaz

Los controles de mute, deafen, Push-to-Talk, desconexión y estado de captura serán accesibles desde cualquier vista durante una llamada. Cambiar de canal de texto no abandonará la sala de voz. La interfaz distinguirá estados pendientes, confirmados y fallidos, así como fallos de conexión, dispositivo y codificador.

Cerrar a bandeja y cerrar definitivamente deberán ser acciones diferenciadas, con preferencias explícitas. Usar navegación por teclado, contraste adecuado, escalado de texto, tema configurable y señales que no dependan exclusivamente del color. Mantener una interfaz propia y coherente, centrada en conversaciones; no copiar visualmente un producto existente.

### 14.12. Documentación mantenida junto al código

El repositorio debe conservar documentación de arquitectura, protocolo, multimedia, rendimiento, seguridad, pruebas y evolución. La organización concreta queda a criterio del agente; no se exige una ruta específica para cada documento. La documentación describe contratos, responsabilidades, estados, invariantes, fallos y resultados, sin duplicar innecesariamente código ni imponer nombres de funciones.

Se utilizarán Architecture Decision Records (ADR) para decisiones relevantes, registrando contexto, decisión, alternativas, consecuencias y estado. Se recomienda documentar inicialmente decisiones sobre motor multimedia, protocolo, almacenamiento local, política de recursos, privacidad/E2EE y captura de plataforma.

El AGENTS.md del repositorio referenciará esta especificación y establecerá convenciones y comandos reales de desarrollo. No debe duplicar todo el documento ni inventar comandos o rutas todavía inexistentes.

### 14.13. Prioridades y definición de terminado

| Prioridad | Alcance |
|---|---|
| Crítica desde diseño/MVP | SFU, voz, concurrencia, Protobuf, PostgreSQL, autenticación, autorización, dispositivos, contratos, privacidad de capturas y límites de recursos. |
| Alta para MVP o primera versión estable | SQLite y sincronización, simulación de redes, diagnóstico, gaming, captura optimizada, pruebas, instalación y actualizaciones firmadas. |
| Media / posterior | Adaptación avanzada de recursos, perfiles de calidad amplios, E2EE multimedia y soporte de otras plataformas. Preservar interfaces desde ahora. |
| Baja / fuera de alcance inicial | Overlay inyectado, procesos distribuidos sin justificación, bots, comunidades públicas masivas y funcionalidades que no aportan valor al núcleo. |

Una fase se considera terminada cuando su comportamiento y casos de fallo esenciales están implementados, las pruebas pertinentes pasan, se conserva compatibilidad y la documentación refleja resultados reales. Una interfaz con datos simulados, un servicio sin autorización o una ruta multimedia que omita controles críticos no constituyen un producto funcional. Las integraciones parciales deben identificarse claramente.

## 15. Referencias técnicas

- [Rust](https://www.rust-lang.org/)
- [Iced](https://github.com/iced-rs/iced)
- [Tokio](https://tokio.rs/)
- [Axum](https://github.com/tokio-rs/axum)
- [SQLx](https://github.com/launchbadge/sqlx)
- [PostgreSQL](https://www.postgresql.org/docs/)
- [Serde](https://serde.rs/)
- [Protocol Buffers: guía de esquemas proto3](https://protobuf.dev/programming-guides/proto3/)
- [Prost](https://github.com/tokio-rs/prost)
- [Tonic](https://github.com/hyperium/tonic)
- [WebRTC](https://webrtc.org/)
- [WebRTC.rs](https://github.com/webrtc-rs)
- [str0m](https://github.com/algesten/str0m)
- [CPAL](https://github.com/RustAudio/cpal)
- [Opus](https://opus-codec.org/)
- [RNNoise](https://github.com/xiph/rnnoise)
- [Coturn](https://github.com/coturn/coturn)
- [Tracing](https://github.com/tokio-rs/tracing)
- [RFC 3550: RTP y estimación de jitter](https://www.rfc-editor.org/rfc/rfc3550.html)
- [RFC 8836: requisitos de control de congestión multimedia](https://www.rfc-editor.org/rfc/rfc8836.html)
- [RFC 8699, apéndice A: descripción de GCC](https://www.rfc-editor.org/rfc/rfc8699.html#appendix-A)
- [NetEq: jitter buffer adaptativo y reproducción](https://webrtc.googlesource.com/src/+/aeea8ee2f0827d6755259a3691e864371a1a06f3/modules/audio_coding/neteq/g3doc/index.md)
- [RFC 6716: códec Opus](https://www.rfc-editor.org/rfc/rfc6716.html)
- [RFC 7587: Opus sobre RTP, FEC y DTX](https://www.rfc-editor.org/rfc/rfc7587.html)
- [RFC 4585: feedback RTP, NACK y PLI](https://www.rfc-editor.org/rfc/rfc4585.html)
- [RFC 4588: retransmisión RTP](https://www.rfc-editor.org/rfc/rfc4588.html)
- [RFC 8853: simulcast](https://www.rfc-editor.org/rfc/rfc8853.html)
- [RFC 8445: ICE](https://www.rfc-editor.org/rfc/rfc8445.html)
- [RFC 8838: Trickle ICE](https://www.rfc-editor.org/rfc/rfc8838.html)
- [RNNoise: enfoque híbrido DSP y aprendizaje profundo](https://arxiv.org/abs/1709.08243)
- [WebRTC Audio Processing](https://webrtc.googlesource.com/src/+/refs/heads/main/modules/audio_processing/)

- [Microsoft Core Audio: enrutamiento y cambio de dispositivos](https://learn.microsoft.com/en-us/windows/desktop/coreaudio/stream-routing-implementation-considerations)
- [Microsoft Windows Graphics Capture](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture)
- [Microsoft: captura de audio por proceso](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/)
- [windows-rs](https://github.com/microsoft/windows-rs)
- [RFC 9605: Secure Frame (SFrame)](https://www.rfc-editor.org/rfc/rfc9605.html)
- [SQLite: Write-Ahead Logging](https://sqlite.org/wal.html)
- [Loom](https://github.com/tokio-rs/loom)
- [Rust fuzzing](https://rust-fuzz.github.io/book/)
- [cargo-audit](https://github.com/RustSec/rustsec/tree/main/cargo-audit)
- [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)

## 16. Conclusión

Relay será una plataforma de comunicación privada centrada en rendimiento, control y calidad multimedia. Su diferenciación vendrá de una experiencia enfocada en conversaciones y videojuegos, un cliente nativo en Rust y una arquitectura que se pueda adaptar a grupos crecientes sin comprometer la simplicidad del uso inicial.

La primera meta no será crear una plataforma enorme, sino lograr un núcleo de comunicación grupal fiable, seguro y optimizado que sirva de base para todos los desarrollos siguientes. Este documento establece qué debe lograr el producto y qué decisiones preservar; el agente es responsable de elegir cómo implementarlas dentro de estas restricciones y justificar las desviaciones importantes.
