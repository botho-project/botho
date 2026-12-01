## Primeros pasos con Botho

Botho es una criptomoneda centrada en la privacidad, disponible actualmente en su red de pruebas. Los monederos crean un destino de un solo uso para cada pago. Los validadores acuerdan los bloques mediante el protocolo de consenso Stellar (SCP). El tiempo de confirmación depende de la actividad de la red y de la disponibilidad de los validadores.

### ¿Qué hace diferente a Botho?

En la red de pruebas puedes ver el importe de un pago y el bloque en el que se registró. Varios elementos del protocolo determinan qué más revela la cadena.

- Las **direcciones sigilosas** permiten crear un destino distinto para cada pago a tu dirección pública. Tu monedero reconoce esas salidas con sus claves privadas.
- **ML-KEM-768** aporta un secreto compartido que se combina con un intercambio clásico de claves para derivar ese destino. El texto cifrado permanece en la cadena y puede analizarse en el futuro. [Privacidad del destinatario en Botho](/es/docs#privacy)
- El **Acuerdo Bizantino Federado** proporciona firmeza rápida: la seguridad del consenso nunca depende del poder de cómputo (hashpower)
- La **emisión igualitaria** distribuye monedas nuevas mediante minería de CPU con RandomX, deliberadamente desacoplada del consenso: minar genera recompensas pero no otorga voz sobre qué transacciones se confirman
- Las **comisiones progresivas** usan un factor de clúster de 1× a 6× según la procedencia de las monedas. El protocolo destina el 80 % de las comisiones de cada bloque al fondo de la lotería y quema el resto. Se sigue estudiando cómo afecta esto a la concentración de riqueza.

### Crear un monedero

Empezar con Botho solo requiere unos pocos pasos:

1. **Visita la página del Monedero**: haz clic en "Abrir monedero" desde la página de inicio o navega directamente al monedero
2. **Elige "Crear nuevo monedero"**: también puedes importar un monedero existente si tienes una frase de recuperación
3. **Protege tu frase de recuperación**: se te mostrará una frase mnemónica de 24 palabras. Anótala en papel y guárdala en un lugar seguro. Esta frase es la **única forma** de recuperar tus fondos si pierdes el acceso a tu dispositivo
4. **Opcional: Define una contraseña**: añade una contraseña de cifrado para mayor seguridad. Necesitarás esta contraseña cada vez que abras el monedero en este navegador

**Importante:** Nunca compartas tu frase de recuperación con nadie. Cualquiera que tenga estas palabras puede acceder a tus fondos. Nunca la guardes de forma digital (sin capturas de pantalla, sin almacenamiento en la nube, sin gestores de contraseñas).

### Entender la dirección de tu monedero

Abre **Recibir** en tu monedero para copiar la dirección completa. Una dirección de la red de pruebas empieza por `tbotho://2/`. El prefijo correspondiente a la red principal es `botho://2/`. El formato v2 incluye las claves públicas clásicas de visualización y gasto y dos claves públicas poscuánticas. Por eso la dirección tiene varios miles de caracteres.

Comparte la dirección con quien vaya a enviarte fondos. Su monedero usa las claves públicas de esa dirección para crear un destino distinto para cada pago. La frase de recuperación y las claves privadas se quedan contigo.

### Recibir tu primer pago

Cuando alguien te envía BTH:

1. Usa tu dirección pública para derivar una dirección única de un solo uso
2. La transacción se difunde a la red y se incluye en un bloque
3. Tu monedero escanea los bloques nuevos y detecta los pagos dirigidos a ti
4. Los fondos aparecen en tu saldo, normalmente en un bloque: el tiempo de bloque se adapta a la carga de la red, desde 3 segundos con tráfico muy alto hasta 40 segundos cuando la red está inactiva

### Enviar pagos

Para enviar BTH a otra persona:

1. Haz clic en el botón **Enviar** de tu monedero
2. Introduce la dirección Botho del destinatario
3. Introduce el importe a enviar
4. Revisa los detalles de la transacción, incluida la comisión
5. Confirma la transacción

Las transacciones son definitivas una vez confirmadas: en Botho no hay contracargos ni reversiones.

### Comisiones de transacción

El monedero muestra la comisión al revisar una transferencia. El mínimo depende del tamaño de la transacción, del número de salidas y mensajes y de la procedencia de las monedas. Puede aplicarse un cargo adicional según el valor y el tiempo de tenencia. Los nodos que retransmiten transacciones pueden elevar su mínimo cuando la red se congestiona.

El protocolo destina el 80 % de las comisiones de cada bloque al fondo de la lotería y quema el resto. El límite de pago por bloque permite que parte del fondo pase a sorteos posteriores.

### Buenas prácticas de seguridad

- **Haz una copia de tu frase de recuperación** en papel, guardada en un lugar seguro
- **Usa una contraseña** para cifrar tu monedero en el navegador
- **Considera ejecutar tu propio nodo** para lograr la máxima privacidad
- **Verifica las direcciones con cuidado** antes de enviar fondos: las transacciones no se pueden revertir
