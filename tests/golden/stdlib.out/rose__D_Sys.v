`timescale 1ns / 1ns
module rose__D_Sys (
    input wire clk,
    input wire rst,
    input wire x,
    output wire y
);
    reg armed;
    initial armed = 1'd0;
    wire _t4 = armed & x;
    wire _t6;
    wire _t7 = ~_t6;
    wire _t8 = _t4 & _t7;
    wire _t1 = _t8;
    wire _t3 = 1'd1;
    wire _t5 = x;
    always @(posedge clk) begin
        if (rst) begin
            armed <= 1'd0;
        end else begin
            armed <= _t3;
        end
    end
    delay__N_1__T_bool__D_Sys _i0 (.clk(clk), .rst(rst), .x(_t5), .y(_t6));
    assign y = _t1;
endmodule
