`timescale 1ns / 1ns
module past__N_1__T_u4__D_Sys (
    input wire clk,
    input wire rst,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg age;
    initial age = 1'b0;
    wire _t11 = age == 1'b1;
    wire [3:0] _t4;
    always @(posedge clk) begin
        if (rst) begin
            age <= 1'b0;
        end else begin
            age <= _t11 ? age : age + 1'b1;
        end
    end
    delay__N_1__T_u4__D_Sys held (.clk(clk), .rst(rst), .x(x), .y(_t4));
    assign y = _t11 ? _t4 : {4{1'bx}};
endmodule
