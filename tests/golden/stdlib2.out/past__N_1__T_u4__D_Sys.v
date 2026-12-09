// past::<1, u<4>, Sys>  (<std>/root.wire)
`timescale 1ns / 1ns
module past__N_1__T_u4__D_Sys (
    input wire clk,
    input wire rst,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg age;
    initial age = 1'b0;
    wire [3:0] held_y;
    delay__N_1__T_u4__D_Sys held (.clk(clk), .x(x), .y(held_y));
    wire y_t0 = age == 1'b1;
    always @(posedge clk) begin
        if (rst) begin
            age <= 1'b0;
        end else begin
            age <= y_t0 ? age : age + 1'b1;
        end
    end
    assign y = y_t0 ? held_y : {4{1'bx}};
endmodule
