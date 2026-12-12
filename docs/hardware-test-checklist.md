# Lista de pruebas con hardware real

Pruebas que no se pueden automatizar porque dependen del equipo, de los dispositivos de
audio o del escritorio. Hazlas antes de publicar una versión. Anota en cada una el equipo,
la distribución, el escritorio (GNOME, KDE…), si es X11 o Wayland y la versión de Scrivano.

Usa reuniones de prueba, nunca grabaciones de otras personas sin su permiso.

## 1. Desfase entre micrófono y sistema

1. Elige «Micrófono + sistema».
2. Reproduce en el equipo un vídeo con una cuenta atrás hablada y, a la vez, repite cada
   número en voz alta junto al micrófono.
3. Graba 2 minutos y finaliza.
4. En el reproductor, escucha «Mezcla», «Micrófono» y «Sistema».

Correcto si: tu voz y la del vídeo coinciden con menos de 50 ms de diferencia (no se
percibe eco ni retraso) al principio y al final de la grabación.

## 2. Desconectar un dispositivo USB

1. Graba con un micrófono o unos auriculares USB.
2. A los 30 segundos, desconéctalos. Espera 20 segundos y vuelve a conectarlos.
3. Finaliza.

Correcto si: Scrivano avisa del problema en palabras claras, la grabación no se pierde,
el audio anterior y posterior a la desconexión está guardado y la aplicación no se cierra.

## 3. Deriva en una grabación de 1 hora

1. Graba 1 hora con «Micrófono + sistema» (por ejemplo, un vídeo largo y comentarios en
   voz alta cada 10 minutos).
2. Compara el principio y el final de las dos pistas como en la prueba 1.

Correcto si: al final las pistas siguen alineadas (menos de 100 ms) y la duración
coincide con el reloj (±1 segundo).

## 4. Disco lleno

1. Crea una partición o un disco virtual pequeño (por ejemplo 200 MB) y elígelo en
   Ajustes → Sistema → «Carpeta de grabaciones».
2. Graba hasta que se llene.

Correcto si: Scrivano avisa antes de quedarse sin espacio y, al llenarse, guarda lo
grabado hasta ese momento sin dañar las grabaciones anteriores ni la biblioteca.
Después, vuelve a poner la carpeta de siempre.

## 5. Bandeja del sistema en Wayland y KDE

Repite en GNOME (Wayland, con la extensión de indicadores), KDE Plasma (Wayland y X11) y
otro escritorio si es posible:

1. Ajustes → Sistema → «Mostrar el icono»: prueba «Solo al grabar» y «Siempre».
2. Durante una grabación usa el menú del icono: pausar, reanudar, marcador, finalizar.
3. Cierra la ventana mientras grabas.

Correcto si: el icono aparece cuando debe, el menú funciona, y al cerrar la ventana
Scrivano pregunta qué hacer; se oculta solo si el icono se ve y, si no, se minimiza.

## 6. Velocidad con la tarjeta gráfica (Vulkan)

1. Ajustes → Transcripción → «Procesador»: anota lo que dice «Ahora se usa».
2. Pulsa «Probar modelo» con la tarjeta gráfica activada y luego desactivada (reinicia
   Scrivano entre una y otra).

Correcto si: con la tarjeta gráfica el resultado es claramente más rápido que con el
procesador, el texto es igual de bueno y no hay cierres. Anota las dos velocidades.

## 7. Privacidad de la pausa

1. Graba con «Micrófono + sistema».
2. Pulsa «Pausar» (o el atajo Ctrl+Mayús+P). Durante 30 segundos di una frase
   reconocible y reproduce un sonido en el equipo.
3. Reanuda, habla 10 segundos y finaliza.

Correcto si: nada de lo dicho o sonado durante la pausa aparece en el audio ni en el
texto de ninguna pista. Los medidores quedan vacíos mientras está en pausa.

## 8. Recuperación tras un cierre forzado

1. Graba 2 minutos.
2. Cierra Scrivano a la fuerza (`kill -9` con el número de proceso de Scrivano, o
   apagando el equipo).
3. Abre Scrivano otra vez.

Correcto si: Scrivano ofrece recuperar la grabación interrumpida y, al aceptarlo, el
audio hasta el cierre está completo. Si había un trabajo de IA o de transcripción en
marcha, continúa solo después de abrir la aplicación.

## 9. Cierre normal con trabajos en marcha

1. Pide «Generar notas» de una grabación larga.
2. Mientras se crean, cierra Scrivano de forma normal.
3. Ábrelo de nuevo.

Correcto si: la ventana se cierra en menos de 5 segundos y el trabajo continúa al volver
a abrir la aplicación, sin duplicados.
