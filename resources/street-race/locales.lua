-- What players read, by language. The server names a line and its values; each player's game puts it in their language.
-- Add a language by copying `en`: missing lines fall back to English.
Strings = {
    en = {
        -- The page.
        lap = 'Lap', position = 'Position', checkpoint = 'Checkpoint', best = 'Best lap', last = 'Last lap',
        go = 'GO!', getReady = 'Get ready', results = 'Results', finished = 'Finished', dnf = 'Did not finish',
        record = 'Lap record', driver = 'Driver', time = 'Time', starting = 'Starting in', racers = 'Drivers',
        waiting = 'Waiting for drivers', returning = 'Everyone goes back in a moment',
        -- On the map and in the world.
        blip = 'Race: %s', checkpointBlip = 'Checkpoint', finishBlip = 'Finish',
        joinHelp = 'Press %s to join %s',
        -- Lines from the server.
        joined = 'You joined %s. The race starts in %d seconds.', opened = '%s opened a race: %s. Go to its marker or type /race %s to join.',
        already = 'You are in a race. /race leave takes you out.', notRacing = 'You are not in a race.',
        noRoute = 'There is no route called %s. Routes: %s', dead = 'You can\'t join a race right now.', busy = 'Every race is taken. Try again in a few minutes.',
        tooFar = 'Go to the race\'s marker to join.',
        left = '%s left the race.', noCar = 'Your game couldn\'t get you into the car, so you are out of the race.',
        needMore = 'The race needs %d drivers. Still waiting.',
        reset = 'Back to the last checkpoint.', resetWait = 'Wait a moment before the next reset.', getIn = 'Get back in your car, or press %s for a new one.',
        finishedAs = '%s finished in place %d.', lastCall = 'The race ends in %d seconds.', stopped = 'The race was stopped.',
        usage = '/race [route] joins, /race leave, /race reset',
        keyJoin = 'Race: join at the marker', keyReset = 'Race: back to the last checkpoint',
    },
    es = {
        lap = 'Vuelta', position = 'Posición', checkpoint = 'Control', best = 'Mejor vuelta', last = 'Última vuelta',
        go = '¡YA!', getReady = 'Prepárate', results = 'Resultados', finished = 'Terminado', dnf = 'No terminó',
        record = 'Récord de vuelta', driver = 'Piloto', time = 'Tiempo', starting = 'Empieza en', racers = 'Pilotos',
        waiting = 'Esperando pilotos', returning = 'Todos volverán en un momento',
        blip = 'Carrera: %s', checkpointBlip = 'Control', finishBlip = 'Meta',
        joinHelp = 'Pulsa %s para unirte a %s',
        joined = 'Te has unido a %s. La carrera empieza en %d segundos.', opened = '%s ha abierto una carrera: %s. Ve a su marcador o escribe /race %s para unirte.',
        already = 'Ya estás en una carrera. /race leave te saca.', notRacing = 'No estás en una carrera.',
        noRoute = 'No hay ninguna ruta llamada %s. Rutas: %s', dead = 'Ahora no puedes unirte a una carrera.', busy = 'Todas las carreras están ocupadas. Inténtalo en unos minutos.',
        tooFar = 'Ve al marcador de la carrera para unirte.',
        left = '%s ha dejado la carrera.', noCar = 'Tu juego no pudo meterte en el coche, así que quedas fuera de la carrera.',
        needMore = 'La carrera necesita %d pilotos. Seguimos esperando.',
        reset = 'De vuelta al último control.', resetWait = 'Espera un momento antes de volver a hacerlo.', getIn = 'Vuelve a tu coche, o pulsa %s para tener uno nuevo.',
        finishedAs = '%s ha terminado en el puesto %d.', lastCall = 'La carrera acaba en %d segundos.', stopped = 'La carrera se ha detenido.',
        usage = '/race [ruta] te une, /race leave, /race reset',
        keyJoin = 'Carrera: unirse en el marcador', keyReset = 'Carrera: volver al último control',
    },
}

-- A line in `lang` with its values filled in.
function Line(lang, key, ...)
    local text = (Strings[lang] or Strings.en)[key] or Strings.en[key] or tostring(key)
    if select('#', ...) == 0 then return text end
    local ok, out = pcall(string.format, text, ...)
    return ok and out or text
end
