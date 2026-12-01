## ¿Qué descubrió Anthropic?

El 30 de noviembre, Anthropic publicó un algoritmo cuántico que resuelve algunos de los problemas matemáticos de retículos en los que se basa ML-KEM. Su ventaja aparece cuando uno de los parámetros alcanza valores muy grandes. Las tres variantes estandarizadas de ML-KEM mantienen fijo ese parámetro. Según el grupo independiente Cryptography Incident Review Group, con los tamaños actuales el método requeriría muchos más recursos de cálculo que los ataques conocidos, que ya están fuera de nuestro alcance. [Artículo de Anthropic](https://github.com/anthropics/formal-math/blob/487d55985d80f85f6b749248c513ec43eae38336/lattices/papers/01-quasi-polynomial-quantum-algorithms.pdf) · [Evaluación independiente](https://cirg.org/statements/1/)

## ¿Dónde lo usa Botho?

Cuando alguien te paga, su monedero usa la clave pública ML-KEM de tu dirección para crear un secreto compartido. Lo combina con otro secreto obtenido mediante criptografía clásica de curva elíptica para generar un destino de un solo uso para ese pago. Tu monedero usa ambos secretos para reconocer el dinero que has recibido. Para gastarlo, emplea un mecanismo distinto, la firma de anillo clásica. Actualmente, los importes son públicos.

## ¿Qué nos haría cambiar de decisión?

Un pago registrado hoy puede estudiarse años después. Una actualización podría proteger los pagos nuevos, pero los registros antiguos seguirían disponibles. Por eso hemos incluido la privacidad de quienes recibieron pagos en el pasado y la recuperación del monedero en el alcance propuesto para la revisión independiente.

Volveremos a evaluar ML-KEM-768 si investigadores independientes demuestran un ataque de coste sustancialmente menor con los parámetros exactos de Botho, si logran identificar a los destinatarios con esos parámetros o si el NIST cambia sus recomendaciones. Si se adopta otro algoritmo, quienes restauren su monedero con la frase de recuperación deberán poder localizar y gastar los fondos recibidos antes del cambio. [Evaluación técnica de Botho](https://github.com/botho-project/botho/blob/ba48575619ef360e22a0b034101dc0f8753c99a3/docs/security/ml-kem-768-risk-2026-12-01.md)
