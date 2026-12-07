`timescale 1ns / 1ns
module stable__T_u4__D_Sys (
    input wire clk,
    input wire rst,
    input wire [3:0] x,
    output wire y
);
    reg armed;
    initial armed = 1'b0;
    wire [3:0] _t6;
    always @(posedge clk) begin
        if (rst) begin
            armed <= 1'b0;
        end else begin
            armed <= 1'b1;
        end
    end
    delay__N_1__T_u4__D_Sys _i0 (.clk(clk), .rst(rst), .x(x), .y(_t6));
    assign y = ~armed | (x == _t6);
endmodule
