// past::<1, u<3>, Pix>  (<std>/root.wire)
`timescale 1ns / 1ns
module past__N_1__T_u3__D_Pix (
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire [2:0] y
);
    reg age;
    initial age = 1'b0;
    wire [2:0] held_y;
    delay__N_1__T_u3__D_Pix held (.pclk(pclk), .x(x), .y(held_y));
    wire y_t0 = age == 1'b1;
    always @(posedge pclk) begin
        if (prst) begin
            age <= 1'b0;
        end else begin
            age <= y_t0 ? age : age + 1'b1;
        end
    end
    assign y = y_t0 ? held_y : {3{1'bx}};
endmodule
