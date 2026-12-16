# language: es
@demo
Característica: Login de demostración

  Antecedentes:
    Dado un espacio limpio de 800 por 600

  Escenario: Login válido
    Dado la aplicación de fixture en "/login"
    Cuando completo el campo "Email" con "agente@example.test"
    Y completo el campo "Password" con el secreto "PASSWORD"
    Y pulso el botón "Sign in"
    Entonces aparece "Welcome"
    Y la URL contiene "/welcome"
    Y capturo evidencia

  Escenario: Teclado y espera
    Dado navego a "/search"
    Cuando hago clic en "Query"
    Y escribo "gherkin"
    Y pulso Enter
    Y espero 300 ms
    Entonces aparece "Gherkin runner"
    Y no hay errores JavaScript no permitidos
