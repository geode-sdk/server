UPDATE developers d
SET username = d.username || '_' || d.id
WHERE EXISTS (
    SELECT 1 FROM developers o
    WHERE LOWER(o.username) = LOWER(d.username)
    AND o.id < d.id
);

CREATE UNIQUE INDEX developers_username_lower_idx ON developers (LOWER(username));
