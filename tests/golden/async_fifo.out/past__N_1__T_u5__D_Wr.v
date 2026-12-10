// past::<1, u<5>, Wr>  (<std>/root.wire)
`timescale 1ns / 1ns
module past__N_1__T_u5__D_Wr (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    input wire wrst_n,
    input wire [4:0] x,
    output wire [4:0] y
);
    reg age;
    wire [4:0] held_y;
    delay__N_1__T_u5__D_Wr held (.wclk(wclk), .x(x), .y(held_y));
    wire y_t0 = age == 1'b1;
    always @(posedge wclk or negedge wrst_n) begin
        if (!wrst_n) begin
            age <= 1'b0;
        end else begin
            age <= y_t0 ? age : age + 1'b1;
        end
    end
    assign y = y_t0 ? held_y : {5{1'bx}};
    /* verilator lint_on SYNCASYNCNET */
endmodule
