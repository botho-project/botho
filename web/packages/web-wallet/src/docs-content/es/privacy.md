## Funciones de privacidad

Tu monedero Botho te da una dirección que puedes compartir. Cada pago a esa dirección crea un destino de un solo uso distinto en la cadena. También quedan registrados el importe de la salida, la comisión y el bloque que contiene el pago. Si alguien conoce el importe de una factura y cuándo se pagó, podría asociar ese pago contigo.

### Cómo recibes un pago

Imagina que dos personas envían fondos a la dirección publicada en tu página de donaciones. El monedero de cada persona genera una clave de un solo uso a partir de tu dirección pública, un intercambio clásico Diffie–Hellman y un secreto compartido ML-KEM-768. Cada salida contiene su propia clave y su propio texto cifrado ML-KEM.

Para encontrar esos pagos, tu monedero usa la clave privada de visualización y la clave secreta ML-KEM. Así puede reconocer las dos salidas como tuyas. Para gastar los fondos también necesita la clave privada de gasto. Quien tenga tu frase de recuperación puede restaurar estas claves.

### Gastos y firmas de anillo

Para cada entrada, el monedero firma con CLSAG usando por defecto un anillo de 20 salidas candidatas. La firma demuestra que quien gasta controla un miembro del anillo. Los importes públicos de las entradas y salidas pueden ayudar a descartar señuelos, por lo que el tamaño del anillo, por sí solo, dice poco sobre cuántos candidatos son plausibles.

En la red de pruebas actual, los importes de los pagos ordinarios y de las recompensas de bloque son públicos. La ocultación de importes mediante compromisos de Pedersen y pruebas de rango está en desarrollo según la decisión ADR 0006. Los mensajes cifrados opcionales usan el secreto compartido clásico. [Alcance de la revisión criptográfica de Botho (en inglés)](https://github.com/botho-project/botho/blob/8b7ea8be/docs/security/external-audit-scope.md)

### Privacidad del destinatario a largo plazo

ML-KEM-768 busca dificultar que se vincule una salida registrada con su destinatario si en el futuro un ordenador cuántico logra romper el intercambio clásico de claves. Cualquiera puede guardar el texto cifrado de un pago de hoy y analizarlo dentro de unos años. Una actualización para los pagos futuros no puede borrar los registros anteriores. Botho utiliza firmas CLSAG clásicas para autorizar los gastos. [Por qué Botho mantiene ML-KEM-768](/es/announcements/ml-kem-768)

### Al usar tu monedero

- Mantén en privado los recibos o facturas cuyo importe y fecha permitan identificar un pago.
- Usa direcciones distintas para las actividades que quieras mantener separadas. Publicar la misma dirección en dos sitios web relaciona esas actividades fuera de la cadena.
- Un nodo remoto puede ver datos de conexión como tu dirección IP. Si ejecutas tu propio nodo, tu monedero puede hacer las consultas a un nodo que controlas.
